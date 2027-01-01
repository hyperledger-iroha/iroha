//! Data availability ingest handlers and persistence helpers for Torii.
pub mod commitments;
#[cfg(feature = "app_api")]
mod custody;
mod floors;
#[cfg(feature = "app_api")]
mod ingest;
mod persistence;
pub mod pin_intents;
#[cfg(any(feature = "app_api", test))]
use sorafs_car::da_commitments as rs16;
#[cfg(feature = "app_api")]
mod source;
mod spool;
#[cfg(feature = "app_api")]
mod taikai;
mod work;
#[cfg(feature = "app_api")]
pub(crate) use custody::{MediaCustody, spawn_media_custody_worker};
#[cfg(feature = "app_api")]
pub use ingest::upload::handler_post_da_parts;
#[cfg(feature = "app_api")]
pub use ingest::{handler_get_da_manifest, handler_post_da_ingest};
use iroha_core::state::{StateReadOnly, WorldReadOnly};
use iroha_data_model::{
    account::AccountId, da::ingest::DaIngestAdmissionPolicyV1, sorafs::pin_registry::StorageClass,
};
use iroha_model_base::topology::LaneId;
pub use persistence::{DaReceiptLog, ReceiptInsertOutcome, ReplayCursorStore};
pub use spool::{DaSpoolAction, DaSpoolActionOutput, DaSpoolBatch, DaSpoolBatchReport, DaSpooler};
use std::collections::BTreeMap;
#[cfg(feature = "app_api")]
pub use taikai::readback::{handler_get_taikai_fragments, handler_get_taikai_shard};
#[cfg(feature = "app_api")]
pub use taikai::spawn_anchor_worker;
#[cfg(feature = "app_api")]
pub(crate) use taikai::stream::Openings;
#[cfg(feature = "app_api")]
pub use taikai::taikai_ingest::recover_pending_lineages as recover_pending_taikai_lineages;
pub(crate) use work::DaWorkLimit;

/// Remove what a stopped process had begun to write into the spool. Call this before any
/// writer starts. This does not look into the ticket directories. There such a file leaves with
/// its paid fragment, and a few small ones of ordinary data stay.
///
/// # Errors
/// Fails when a spool directory cannot be listed or a file cannot be removed.
#[cfg(feature = "app_api")]
pub(crate) fn remove_unpublished_artifacts(spool: &std::path::Path) -> std::io::Result<usize> {
    if spool.as_os_str().is_empty() {
        return Ok(0);
    }
    let taikai = spool.join(taikai::TAIKAI_SPOOL_SUBDIR);
    Ok(persistence::remove_unpublished_artifacts(spool)?
        + persistence::remove_unpublished_artifacts(&taikai)?)
}

/// The request bounds raw index work. Reserve the much larger owned records
/// only for visible rows, keeping at most one pointer per scanned row in the
/// meantime. The continuation always refers to the last raw row examined.
fn visible_page<'a, T: Clone + 'a>(
    mut ordered: impl Iterator<Item = &'a T>,
    limit: usize,
    mut is_visible: impl FnMut(&T) -> bool,
) -> Result<(Vec<T>, Option<&'a T>), std::collections::TryReserveError> {
    let mut selected = Vec::new();
    let mut last_examined = None;
    for (index, row) in ordered.by_ref().take(limit).enumerate() {
        last_examined = Some(row);
        if is_visible(row) {
            if selected.is_empty() {
                selected.try_reserve_exact(limit - index)?;
            }
            selected.push(row);
        }
    }
    let continuation = ordered.next().and(last_examined);
    let mut rows = Vec::new();
    rows.try_reserve_exact(selected.len())?;
    rows.extend(selected.into_iter().cloned());
    Ok((rows, continuation))
}

fn page_capacity_error() -> crate::Error {
    crate::Error::Query(iroha_data_model::ValidationFail::QueryFailed(
        iroha_data_model::query::error::QueryExecutionFail::CapacityLimit,
    ))
}

/// One generation-stable view of committed DA admission policy and lane incarnations.
#[derive(Clone, Debug)]
pub struct DaIngestAdmissionSnapshot {
    policy: Option<DaIngestAdmissionPolicyV1>,
    active_incarnations: BTreeMap<LaneId, iroha_crypto::Hash>,
}
impl DaIngestAdmissionSnapshot {
    /// Return whether the snapshot authorizes an exact producer scope.
    #[must_use]
    pub(crate) fn authorizes(&self, owner: &AccountId, lane_id: LaneId, epoch: u64) -> bool {
        if iroha_data_model::taikai::TaikaiStreamBindingV1::is_stream_epoch(epoch) {
            return false;
        }
        let Some(policy) = self.policy.as_ref() else {
            return false;
        };
        let Some(incarnation) = self.active_incarnations.get(&lane_id).copied() else {
            return false;
        };
        policy.authorizes(owner, lane_id, incarnation, epoch)
    }

    /// Return whether the snapshot retains an exact active replay window.
    #[must_use]
    pub(crate) fn retains(&self, lane_id: LaneId, epoch: u64) -> bool {
        // A change to the generic DA producer policy cannot reset a paid stream's cursor.
        if iroha_data_model::taikai::TaikaiStreamBindingV1::is_stream_epoch(epoch) {
            return true;
        }
        let Some(policy) = self.policy.as_ref() else {
            return false;
        };
        let Some(lane) = policy.lane(lane_id) else {
            return false;
        };
        self.active_incarnations.get(&lane_id) == Some(&lane.lane_incarnation)
            && lane.admits_epoch(epoch)
    }

    /// Return whether the committed policy is present.
    #[must_use]
    pub(crate) const fn is_configured(&self) -> bool {
        self.policy.is_some()
    }
}

/// Capture the committed DA admission policy and active incarnations from one state view.
///
/// # Errors
///
/// Returns an error when the reserved policy payload is malformed. Absence is
/// represented explicitly and makes DA ingest fail closed without destroying
/// pre-upgrade replay evidence during startup.
pub fn committed_da_ingest_admission_snapshot(
    state: &iroha_core::state::State,
) -> Result<DaIngestAdmissionSnapshot, String> {
    let view = state.view();
    let committed_height = u64::try_from(view.height())
        .map_err(|_| "committed state height does not fit the DA admission height domain")?;
    let proposal_height = committed_height
        .checked_add(1)
        .ok_or_else(|| "DA admission proposal height overflowed".to_owned())?;
    let policy = view
        .world()
        .parameters()
        .custom()
        .get(&DaIngestAdmissionPolicyV1::parameter_id())
        .map(|custom| {
            DaIngestAdmissionPolicyV1::from_custom_parameter(custom)
                .map_err(|error| error.to_string())?
                .ok_or_else(|| "reserved DA admission parameter changed identity".to_owned())
        })
        .transpose()?;
    let active_incarnations = policy
        .as_ref()
        .map(|policy| {
            policy
                .lanes
                .iter()
                .filter_map(|lane| {
                    view.lane_incarnation_at_height(lane.lane_id, proposal_height)
                        .map(|incarnation| (lane.lane_id, incarnation))
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(DaIngestAdmissionSnapshot {
        policy,
        active_incarnations,
    })
}
fn storage_class_label(class: StorageClass) -> &'static str {
    match class {
        StorageClass::Hot => "hot",
        StorageClass::Warm => "warm",
        StorageClass::Cold => "cold",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::da::ingest::DaIngestAdmissionLaneV1;
    use iroha_test_samples::ALICE_ID;

    #[test]
    fn visible_page_sizes_output_by_matches_and_continues_after_hidden_rows() {
        let entries = [10, 20, 30, 40, 50];
        let (page, after) = visible_page(entries.iter(), 4, |&row| row == 20).unwrap();
        assert_eq!(page, [20]);
        assert_eq!(page.capacity(), 1);
        assert_eq!(after, Some(&40));
        let (tail, after) = visible_page(entries[4..].iter(), 4, |_| true).unwrap();
        assert_eq!(tail, [50]);
        assert_eq!(tail.capacity(), 1);
        assert_eq!(after, None);
    }

    #[test]
    fn visible_page_capacity_refusal_is_retryable() {
        let rows = [1];
        assert!(visible_page(rows.iter(), usize::MAX, |_| true).is_err());
        assert!(matches!(
            page_capacity_error(),
            crate::Error::Query(iroha_data_model::ValidationFail::QueryFailed(
                iroha_data_model::query::error::QueryExecutionFail::CapacityLimit
            ))
        ));
    }

    #[test]
    fn generic_policy_cannot_grant_or_retire_paid_streams() {
        let lane = LaneId::SINGLE;
        let incarnation = iroha_crypto::Hash::new(b"lane");
        let stream = 0xfa00_0000_0000_0001;
        let mut snapshot = DaIngestAdmissionSnapshot {
            policy: None,
            active_incarnations: BTreeMap::from([(lane, incarnation)]),
        };
        assert!(snapshot.retains(lane, stream));
        assert!(!snapshot.retains(lane, 1));
        assert!(!snapshot.authorizes(&ALICE_ID, lane, stream));
        snapshot.policy = Some(DaIngestAdmissionPolicyV1 {
            version: DaIngestAdmissionPolicyV1::VERSION,
            revision: 1,
            expected_previous_policy_hash: None,
            lanes: vec![DaIngestAdmissionLaneV1 {
                lane_id: lane,
                lane_incarnation: incarnation,
                producers: vec![ALICE_ID.clone()],
                current_epoch: stream,
                grace_epoch: Some(1),
            }],
        });
        assert!(snapshot.authorizes(&ALICE_ID, lane, 1));
        assert!(!snapshot.authorizes(&ALICE_ID, lane, stream));
        assert!(snapshot.retains(lane, stream));
        snapshot.active_incarnations.clear();
        assert!(!snapshot.retains(lane, 1));
        assert!(snapshot.retains(lane, stream));
    }
}
