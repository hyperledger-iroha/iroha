//! Canonical public topology instruction schema, without runtime authority capabilities.
use super::{IntoSchema, assert_exported};
use iroha_data_model::isi::sorafs::MutateSorafsTopologyAuthority;
use iroha_executor_data_model::permission::sorafs::{
    CanCheckSorafsTopologyApproval, CanManageSorafsTopologyCustody,
    CanOperateSorafsTopologyApproval,
};

#[test]
fn topology_instruction_exports_its_complete_typed_v1_schema() {
    let mut expected = MutateSorafsTopologyAuthority::schema();
    CanManageSorafsTopologyCustody::update_schema_map(&mut expected);
    CanOperateSorafsTopologyApproval::update_schema_map(&mut expected);
    CanCheckSorafsTopologyApproval::update_schema_map(&mut expected);
    assert_exported(&expected);
    for name in [
        "MutateSorafsTopologyAuthority",
        "TopologyTransitionV1",
        "TopologyActionV1",
        "CanManageSorafsTopologyCustody",
        "CanOperateSorafsTopologyApproval",
        "CanCheckSorafsTopologyApproval",
    ] {
        assert_eq!(
            expected
                .iter()
                .filter(|(_, entry)| entry.type_name == name)
                .count(),
            1,
            "canonical topology descriptor occurs once: {name}"
        );
    }
}
