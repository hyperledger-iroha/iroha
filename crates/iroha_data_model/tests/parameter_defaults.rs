//! Parameter default sanity checks.

use iroha_data_model::parameter::Parameters;

#[test]
fn sumeragi_defaults_have_nonzero_cadence() {
    let params = Parameters::default();

    assert!(params.sumeragi.block_time_ms > 0);
}
