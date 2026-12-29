use super::*;

fn council_key() -> PublicKey {
    PublicKey::from_str("ed01206355691C178A8FF91007A7478AFB955EF7352C63E7B25703984CF78B26E21A56")
        .expect("valid fixture council key")
}

fn valid_config() -> SorafsAdmissionConfig {
    SorafsAdmissionConfig {
        envelopes_dir: Some(PathBuf::from("admission")),
        trusted_council_keys: vec![council_key()],
        signature_threshold: 1,
    }
}

#[test]
fn conversion_accepts_explicit_ed25519_quorum() {
    let mut emitter = Emitter::new();
    let actual = valid_config()
        .into_actual(&mut emitter)
        .expect("admission config");
    assert!(emitter.into_result().is_ok());
    assert_eq!(actual.trusted_council_keys, vec![council_key()]);
    assert_eq!(actual.signature_threshold.get(), 1);
}

#[test]
fn conversion_rejects_missing_trust_roots_or_threshold() {
    let mut missing_keys = valid_config();
    missing_keys.trusted_council_keys.clear();
    let mut emitter = Emitter::new();
    assert!(missing_keys.into_actual(&mut emitter).is_none());
    assert!(emitter.into_result().is_err());

    let mut zero_threshold = valid_config();
    zero_threshold.signature_threshold = 0;
    let mut emitter = Emitter::new();
    assert!(zero_threshold.into_actual(&mut emitter).is_none());
    assert!(emitter.into_result().is_err());

    let mut excessive_threshold = valid_config();
    excessive_threshold.signature_threshold = 2;
    let mut emitter = Emitter::new();
    assert!(excessive_threshold.into_actual(&mut emitter).is_none());
    assert!(emitter.into_result().is_err());
}

#[test]
fn conversion_rejects_duplicates_non_ed25519_and_policy_without_directory() {
    let mut duplicate = valid_config();
    duplicate.trusted_council_keys.push(council_key());
    let mut emitter = Emitter::new();
    assert!(duplicate.into_actual(&mut emitter).is_none());
    assert!(emitter.into_result().is_err());

    let secp = KeyPair::try_from_seed(vec![0x31; 32], Algorithm::Secp256k1)
        .expect("derive secp256k1 test key")
        .public_key()
        .clone();
    let mut wrong_algorithm = valid_config();
    wrong_algorithm.trusted_council_keys = vec![secp];
    let mut emitter = Emitter::new();
    assert!(wrong_algorithm.into_actual(&mut emitter).is_none());
    assert!(emitter.into_result().is_err());

    let without_directory = SorafsAdmissionConfig {
        envelopes_dir: None,
        trusted_council_keys: vec![council_key()],
        signature_threshold: 1,
    };
    let mut emitter = Emitter::new();
    assert!(without_directory.into_actual(&mut emitter).is_none());
    assert!(emitter.into_result().is_err());
}

#[test]
fn discovery_enabled_requires_admission_policy() {
    let mut discovery = SorafsDiscovery::default();
    discovery.discovery_enabled = true;
    let mut emitter = Emitter::new();
    let parsed = discovery.parse(&mut emitter);
    assert!(parsed.admission.is_none());
    assert!(emitter.into_result().is_err());
}
