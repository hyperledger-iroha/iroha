//! Historical availability authority supplied by the node's authenticated schedule owner.

use crate::execution_attempt::ExecutionAttemptError as Attempt;
use std::io;

use iroha_sumeragi::{
    availability::{AvailabilitySource, SourceConfig},
    types::Hash32,
};

/// An independently authenticated historical schedule, permanently bound to one instance.
///
/// Production implementations resolve the exact signed-genesis/certified-prefix authority,
/// including lane incarnation, original committee, parameters and availability layout. They
/// must never infer authority from the body or certificate currently being read. A failed
/// authentication or corrupt schedule is an error; only genuinely unknown authority is absent.
pub trait AvailabilitySchedule: Send + Sync {
    /// Immutable instance bound when this schedule owner was constructed.
    fn instance(&self) -> Hash32;

    /// Resolve the complete independently authenticated authority for `height`.
    /// A schedule holding an originally funded configuration shares it instead of copying it.
    ///
    /// # Errors
    /// Historical state is corrupt, cannot be authenticated, or cannot be read.
    fn height_config(&self, height: u64) -> Result<Option<SourceConfig>, Attempt<io::Error>>;

    /// Authenticated checkpoint or archived startup headers without body custody.
    /// Ordinary schedules use the complete committed-entry source.
    ///
    /// # Errors
    /// Original proof, State identity, source or local resource failure.
    fn checkpoint_headers(
        &self,
        _first: u64,
        _last: u64,
    ) -> Result<Option<Vec<iroha_sumeragi::message::BlockHeader>>, Attempt<io::Error>> {
        Ok(None)
    }

    /// The last merged block of this lane incarnation in the original Taira encoding, from the
    /// authenticated archive walk. It is also the last original block, on the condition that the
    /// lane store ended at its merge cursor. An original block above the cursor would be read as
    /// a current one and refused. Every other instance and network has none.
    ///
    /// There is no default: for `None` a lane store creates a missing folder, so a schedule
    /// that forgot its cut tip would start a new lane in place of an archived one.
    fn lane_cut_tip(&self) -> Option<super::lanes::original::LaneCutTip>;
}

/// Bind caller-selected identity to the independent historical schedule before any disk read.
/// No artifact bytes or claimed source fields enter this operation.
pub(super) fn resolve_source(
    schedule: &dyn AvailabilitySchedule,
    instance: Hash32,
    height: u64,
    block_hash: Hash32,
) -> Result<Option<AvailabilitySource>, Attempt<io::Error>> {
    if schedule.instance() != instance {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "availability schedule belongs to another instance",
        )
        .into());
    }
    let Some(config) = schedule.height_config(height)? else {
        return Ok(None);
    };
    AvailabilitySource::new(instance, height, block_hash, config)
        .map(Some)
        .map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid historical availability source: {error:?}"),
            )
            .into()
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sumeragi::body_record::tests::fixture;
    use iroha_sumeragi::types::HeightConfig;

    struct Schedule {
        instance: Hash32,
        config: Option<HeightConfig>,
        fail: bool,
    }
    impl AvailabilitySchedule for Schedule {
        fn instance(&self) -> Hash32 {
            self.instance
        }
        fn height_config(&self, _height: u64) -> Result<Option<SourceConfig>, Attempt<io::Error>> {
            if self.fail {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "corrupt authenticated prefix",
                )
                .into());
            }
            Ok(self.config.clone().map(Into::into))
        }
        fn lane_cut_tip(&self) -> Option<crate::sumeragi::lanes::original::LaneCutTip> {
            None
        }
    }
    #[test]
    fn exact_requested_identity_and_complete_historical_configuration_are_bound() {
        let (_, source, _) = fixture(1);
        let schedule = Schedule {
            instance: source.instance(),
            config: Some(source.config().clone()),
            fail: false,
        };
        let resolved = resolve_source(
            &schedule,
            source.instance(),
            source.height(),
            source.block_hash(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(resolved, source);
        let other = Hash32([0x33; 32]);
        assert_eq!(
            resolve_source(&schedule, source.instance(), source.height(), other)
                .unwrap()
                .unwrap()
                .block_hash(),
            other
        );
        assert!(resolve_source(&schedule, other, source.height(), source.block_hash()).is_err());
    }
    #[test]
    fn absence_and_corrupt_or_out_of_range_authority_remain_distinct() {
        let (_, source, _) = fixture(1);
        let mut schedule = Schedule {
            instance: source.instance(),
            config: None,
            fail: false,
        };
        assert!(
            resolve_source(&schedule, source.instance(), 1, source.block_hash())
                .unwrap()
                .is_none()
        );
        schedule.fail = true;
        assert!(resolve_source(&schedule, source.instance(), 1, source.block_hash()).is_err());
        schedule.fail = false;
        let mut config = source.config().clone();
        config.epoch.first_height = 2;
        schedule.config = Some(config);
        assert!(resolve_source(&schedule, source.instance(), 1, source.block_hash()).is_err());
    }
}
