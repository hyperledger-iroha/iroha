use super::*;

#[test]
fn environment_chain_id_uses_the_canonical_data_model_parser() {
    let valid = ChainIdInConfig::from_env_str(Cow::Borrowed("iroha.mainnet:v1-alpha_2"))
        .expect("canonical chain id");
    assert_eq!(valid.0.as_str(), "iroha.mainnet:v1-alpha_2");

    for invalid in [
        Cow::Borrowed(""),
        Cow::Borrowed("-leading"),
        Cow::Borrowed("contains space"),
        Cow::Owned("x".repeat(iroha_data_model::id::MAX_CHAIN_ID_BYTES + 1)),
    ] {
        assert!(ChainIdInConfig::from_env_str(invalid).is_err());
    }
}
