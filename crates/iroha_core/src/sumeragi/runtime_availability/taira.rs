//! Core restart metadata across Taira's authenticated archive boundary.
//! Archived decisions never supply current payloads or custody.

use std::io;

use iroha_data_model::sumeragi_finality::{
    SumeragiFinalityProof, taira_history::TairaSourceAnchorV1,
};
use iroha_sumeragi::message::BlockHeader;

use super::{Attempt, Hash32, ScheduledConfig, ScheduledSlot, invalid};
use crate::sumeragi::finality::ProofError;

/// Only the last archived execution can select the first native height.
pub(super) fn first_schedule(
    archived: &TairaSourceAnchorV1,
    height: u64,
) -> Result<ScheduledConfig, Attempt<io::Error>> {
    match &archived.commitment().schedule.next {
        ScheduledSlot::Ready(config)
            if config.height == height && archived.height().checked_add(1) == Some(height) =>
        {
            Ok(config.clone())
        }
        _ => Err(invalid("archived Taira parent has no exact successor schedule").into()),
    }
}

/// Recover the exact archived part of the restart window by walking down
/// from A, then return it in the ascending order required by Core.
pub(super) fn startup_window(
    archived: &TairaSourceAnchorV1,
    instance: Hash32,
    first: u64,
    last: u64,
    mut read: impl FnMut(u64) -> Result<SumeragiFinalityProof, Attempt<io::Error>>,
) -> Result<Vec<BlockHeader>, Attempt<io::Error>> {
    if first <= 1 || first > last || last != archived.height() {
        return Err(invalid("Taira startup window must end at the audited boundary").into());
    }
    let count = usize::try_from(last - first + 1).map_err(invalid)?;
    let layout = std::alloc::Layout::array::<BlockHeader>(count).map_err(invalid)?;
    norito::core::classify_decode_attempt(|| {
        norito::core::reserve_decode_allocation(layout.size())
    })
    .map_err(|error| crate::execution_attempt::canonical_decode_attempt_error(error, invalid))?;
    let mut headers = Vec::new();
    headers.try_reserve_exact(count).map_err(|original| {
        Attempt::Deferred(
            iroha_allocation::AllocatorRefusal::from_vec_reserve(original, layout).into(),
        )
    })?;
    let mut cursor = archived.header_cursor();
    for height in (first..=last).rev() {
        let proof = read(height)?;
        let header =
            cursor
                .read_previous(&proof)
                .map_err(|error| match ProofError::from(error) {
                    ProofError::Deferred(local) => Attempt::Deferred(local),
                    other => Attempt::Rejected(invalid(other)),
                })?;
        if header.height != height || header.instance != instance {
            return Err(invalid("Taira startup history changed instance or height").into());
        }
        headers.push(header);
    }
    headers.reverse();
    Ok(headers)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::sumeragi_finality::taira_history::TairaOriginV1;

    fn proof(height: u64) -> SumeragiFinalityProof {
        let bytes: &[u8] = match height {
            1 => include_bytes!("../../../../../fixtures/sumeragi/taira-adoption/1.norito"),
            2 => include_bytes!("../../../../../fixtures/sumeragi/taira-adoption/2.norito"),
            3 => include_bytes!("../../../../../fixtures/sumeragi/taira-adoption/3.norito"),
            _ => unreachable!(),
        };
        norito::decode_canonical_with_limits(bytes, norito::canonical_decode_limits(bytes.len()))
            .unwrap()
    }

    #[test]
    fn startup_reopens_original_headers_and_only_the_certified_successor_schedule() {
        let origin = TairaOriginV1::authenticate(&proof(1)).unwrap();
        let instance = origin.instance();
        let mut walk = origin.into_history();
        let parent = walk.advance_with_source_anchor(&proof(2)).unwrap();
        let archived = walk.advance_with_source_anchor(&proof(3)).unwrap();
        let mut reads = Vec::new();
        let headers = startup_window(&archived, instance, 2, 3, |height| {
            reads.push(height);
            Ok(proof(height))
        })
        .unwrap();
        assert_eq!(reads, [3, 2]);
        assert_eq!([headers[0].height, headers[1].height], [2, 3]);
        assert_eq!(headers[1].parent_hash.0, parent.core_hash());
        assert_eq!(headers[1].parent_result.0, parent.result());
        assert_eq!(headers.len(), 2);
        let next = first_schedule(&archived, 4).unwrap();
        assert_eq!(next.height, 4);
        assert_eq!(
            archived.commitment().schedule.next,
            ScheduledSlot::Ready(next)
        );
        assert!(first_schedule(&archived, 3).is_err());
        assert!(first_schedule(&archived, 5).is_err());
        assert_eq!(
            startup_window(&archived, instance, 3, 3, |height| Ok(proof(height))).unwrap(),
            headers[1..],
        );
        for (first, last) in [(1, 3), (3, 2), (2, 2), (3, 4)] {
            assert!(startup_window(&archived, instance, first, last, |_| unreachable!()).is_err());
        }
        assert!(startup_window(&archived, instance, 2, 3, |_| Ok(proof(3))).is_err());
        assert!(startup_window(&archived, Hash32([0; 32]), 2, 3, |h| Ok(proof(h))).is_err());
        assert!(matches!(
            startup_window(&archived, instance, 2, 3, |h| {
                if h == 2 {
                    return Err(Attempt::Deferred(
                        iroha_allocation::AllocationRefusal::DemandOverflow.into(),
                    ));
                }
                Ok(proof(h))
            }),
            Err(Attempt::Deferred(_))
        ));
    }
}
