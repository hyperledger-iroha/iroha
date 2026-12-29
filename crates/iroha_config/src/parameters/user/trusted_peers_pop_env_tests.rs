use std::{borrow::Cow, str::FromStr};

use super::*;

const PUBLIC_KEY_HEX: &str = "ea01309060D021340617E9554CCBC2CF3CC3DB922A9BA323ABDF7C271FCC6EF69BE7A8DEBCA7D9E96C0F0089ABA22CDAADE4A2";

#[test]
fn trusted_peers_pop_from_env_parses_json() {
    let json = format!(r#"[{{"public_key":"{PUBLIC_KEY_HEX}","pop_hex":"deadbeef"}}]"#);
    let parsed =
        TrustedPeerPops::from_env_str(Cow::Owned(json)).expect("parse trusted_peers_pop env");
    assert_eq!(parsed.0.len(), 1);
    assert_eq!(
        parsed.0[0].public_key,
        iroha_crypto::PublicKey::from_str(PUBLIC_KEY_HEX).expect("public key")
    );
    assert_eq!(parsed.0[0].pop_hex, "deadbeef");
}
