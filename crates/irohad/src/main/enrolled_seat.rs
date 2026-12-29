//! How one launch obtains its supervised execution vote role.

use super::*;
use std::io;

/// A step that runs once after native recovery and before any signer starts. It takes
/// the configuration, the local tip and whether the operator declared a restoration.
pub type BeforeStartV1 = Box<dyn FnOnce(&Config, u64, bool) -> io::Result<()>>;

/// A role that a deployment selected from the parsed configuration.
pub struct EnrolledSeat {
    /// The supervised execution vote role.
    pub(crate) runtime: Arc<dyn PqFinalityRuntimeV1>,
    /// Admission of a key generated on this seat.
    pub(crate) before_start: BeforeStartV1,
}

/// Where the execution vote role of this launch comes from.
pub enum PqFinalityRole {
    /// The launcher has none.
    Absent,
    /// The launcher supplies it for every configuration.
    Fixed(Arc<dyn PqFinalityRuntimeV1>),
    /// The seat's own enrollment decides, after the configuration is parsed.
    Selected(fn(&Config) -> io::Result<Option<EnrolledSeat>>),
}

type ResolvedRole = (Option<Arc<dyn PqFinalityRuntimeV1>>, Option<BeforeStartV1>);

impl PqFinalityRole {
    /// Resolve the role once for a parsed configuration.
    ///
    /// # Errors
    /// Preserves the refusal of a selected enrollment.
    pub(super) fn resolve(self, config: &Config) -> io::Result<ResolvedRole> {
        Ok(match self {
            Self::Absent => (None, None),
            Self::Fixed(runtime) => (Some(runtime), None),
            Self::Selected(select) => select(config)?.map_or((None, None), |seat| {
                (Some(seat.runtime), Some(seat.before_start))
            }),
        })
    }
}

impl PreparedStartup {
    /// Run the enrolled seat's step over this prepared node's configuration and tip.
    pub(super) fn admit_enrolled_seat(
        &self,
        step: BeforeStartV1,
        restored: bool,
    ) -> io::Result<()> {
        let tip = u64::try_from(self.native.block_count.0).map_err(io::Error::other)?;
        step(self.config(), tip, restored)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_config::base::toml::TomlSource;
    use iroha_core::sumeragi::{
        finality::pq::{
            publisher::{PqFinalityPublisherV1, PqPublisherStepV1},
            service::RecoveredGenesisV1,
        },
        node::NodeIdentity,
    };
    use iroha_data_model::NetworkId;

    struct Role;

    impl PqFinalityRuntimeV1 for Role {
        fn open(
            &self,
            _: &RecoveredGenesisV1,
            _: &NodeIdentity,
        ) -> io::Result<PqFinalityPublisherV1> {
            panic!("choosing a role must not open its custody")
        }

        fn votes(&self, _: NetworkId, _: u64) -> Vec<Vec<u8>> {
            panic!("choosing a role must not read votes")
        }

        fn publish(&self, _: NetworkId, _: &PqPublisherStepV1) -> bool {
            panic!("choosing a role must not publish")
        }
    }

    fn resolved(role: PqFinalityRole) -> io::Result<(bool, bool)> {
        let table = crate::config_tests::minimal_config_table();
        let config = Config::from_toml_source(TomlSource::inline(table)).unwrap();
        role.resolve(&config)
            .map(|(runtime, step)| (runtime.is_some(), step.is_some()))
    }

    #[test]
    fn only_a_selected_seat_has_a_step_before_its_signers_start() {
        assert_eq!(resolved(PqFinalityRole::Absent).unwrap(), (false, false));
        assert_eq!(
            resolved(PqFinalityRole::Fixed(Arc::new(Role))).unwrap(),
            (true, false)
        );
        // A seat without an enrollment starts exactly like a launcher without the role.
        assert_eq!(
            resolved(PqFinalityRole::Selected(|_| Ok(None))).unwrap(),
            (false, false)
        );
        let seat = PqFinalityRole::Selected(|_| {
            Ok(Some(EnrolledSeat {
                runtime: Arc::new(Role),
                before_start: Box::new(|_, _, _| Ok(())),
            }))
        });
        assert_eq!(resolved(seat).unwrap(), (true, true));
    }

    #[test]
    fn a_refused_enrollment_never_becomes_an_absent_role() {
        let refused = PqFinalityRole::Selected(|_| Err(io::Error::other("invalid enrollment")));
        assert_eq!(
            resolved(refused).unwrap_err().to_string(),
            "invalid enrollment"
        );
    }
}
