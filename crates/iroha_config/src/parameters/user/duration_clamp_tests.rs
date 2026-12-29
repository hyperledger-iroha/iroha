use std::{
    fs,
    num::{NonZeroU32, NonZeroU64, NonZeroUsize},
    path::{Path, PathBuf},
    str::FromStr,
    time::{Duration, Duration as StdDuration},
};

use iroha_config_base::{
    read::ConfigReader,
    toml::TomlSource,
    util::{Bytes, Emitter},
};
use iroha_crypto::{Algorithm, ExposedPrivateKey, KeyPair};
use iroha_data_model::{
    account::AccountId,
    name::Name,
    sorafs::orderbook::{ORDERBOOK_MAX_FILLS_PER_EXECUTION_V1, ORDERBOOK_MAX_MAINTENANCE_ITEMS_V1},
};
use iroha_primitives::numeric::Quantity;
use toml::{Table, Value};

use crate::parameters::{
    actual, defaults,
    user::{SoracloudRuntime, SoracloudRuntimeHuggingFace},
};

const MINIMAL_CONFIG: &str = include_str!(
    "../../../tests/fixtures/user_parameters/telemetry_profile_round_trips_via_strings_01.conf"
);

fn base_table() -> Table {
    toml::from_str(MINIMAL_CONFIG).expect("parse minimal config")
}

fn table_with(overlay: &str) -> Table {
    fn merge(target: &mut Table, overlay: Table) {
        for (key, value) in overlay {
            match (target.get_mut(&key), value) {
                (Some(Value::Table(target)), Value::Table(overlay)) => merge(target, overlay),
                (_, value) => {
                    target.insert(key, value);
                }
            }
        }
    }

    let mut table = base_table();
    merge(
        &mut table,
        toml::from_str(overlay).expect("parse test configuration overlay"),
    );
    table
}

fn load_root(table: Table) -> actual::Root {
    actual::Root::from_toml_source(TomlSource::inline(table)).expect("load minimal config")
}

fn assert_root_rejected(table: Table, reason: &str) {
    assert!(
        actual::Root::from_toml_source(TomlSource::inline(table)).is_err(),
        "{reason}"
    );
}

fn assert_overlay_rejected(overlay: &str, reason: &str) {
    assert_root_rejected(table_with(overlay), reason);
}

fn load_user_root(table: Table) -> super::Root {
    ConfigReader::new()
        .with_toml_source(TomlSource::inline(table))
        .read_and_complete::<super::Root>()
        .expect("load minimal user config")
}

fn native_signer_bindings_toml(context: &str, seeds: [u8; 4]) -> String {
    [
        ("proof_outcome", "proof-outcome"),
        ("repair", "repair"),
        ("reserve", "reserve"),
        ("orderbook", "orderbook"),
    ]
    .into_iter()
    .zip(seeds)
    .map(|((role, handle_role), seed)| {
        let signer =
            KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).expect("native signer");
        let public_key_hex = hex::encode(signer.public_key().to_bytes().1);
        let authority = AccountId::new(signer.public_key().clone())
            .to_i105_for_discriminant(defaults::common::CHAIN_DISCRIMINANT)
            .expect("native signer authority");
        let policy_digest_hex = hex::encode([seed; 32]);
        format!(
            r#"
[storage.native_transaction_signers.{role}]
handle = "hsm://sorafs/{handle_role}/{context}-primary"
authority = "{authority}"
algorithm = "ed25519"
public_key_hex = "{public_key_hex}"
revision = 1
policy_digest_hex = "{policy_digest_hex}"
"#
        )
    })
    .collect::<Vec<_>>()
    .join("")
}

fn table_with_soracloud_hf_values(values: &[(&str, i64)]) -> Table {
    let mut table = base_table();
    let runtime = table
        .entry("soracloud_runtime")
        .or_insert_with(|| Value::Table(Table::new()))
        .as_table_mut()
        .expect("soracloud_runtime table");
    let hf = runtime
        .entry("hf")
        .or_insert_with(|| Value::Table(Table::new()))
        .as_table_mut()
        .expect("soracloud_runtime.hf table");
    for (field, value) in values {
        hf.insert((*field).to_owned(), Value::Integer(*value));
    }
    table
}

fn table_with_soracloud_inrou_values(values: &[(&str, i64)]) -> Table {
    let mut table = base_table();
    let runtime = table
        .entry("soracloud_runtime")
        .or_insert_with(|| Value::Table(Table::new()))
        .as_table_mut()
        .expect("soracloud_runtime table");
    let inrou = runtime
        .entry("inrou")
        .or_insert_with(|| Value::Table(Table::new()))
        .as_table_mut()
        .expect("soracloud_runtime.inrou table");
    for (field, value) in values {
        inrou.insert((*field).to_owned(), Value::Integer(*value));
    }
    table
}

#[test]
fn disabled_offline_profile_canonicalizes_stale_settings_and_commands_during_root_parse() {
    let actual = actual::Root::from_toml_source(TomlSource::inline(table_with(
            include_str!("../../../tests/fixtures/user_parameters/disabled_offline_profile_canonicalizes_stale_settings_and_commands_during_root_parse_01.conf"),
        )))
        .expect("disabled offline profile must ignore dormant optional settings");
    let offline = actual.settlement.offline;
    assert!(!offline.enabled);
    assert!(offline.escrow_required);
    assert!(offline.escrow_accounts.is_empty());
    assert!(offline.kagemusha_release_policy_path.is_none());
    assert!(offline.kagemusha_artifact_dir.is_none());
    assert!(offline.kagemusha_catalog_qualification_seal_path.is_none());
    assert_eq!(
        offline.kagemusha_max_decoded_bytes,
        defaults::settlement::offline::KAGEMUSHA_MAX_DECODED_BYTES
    );
    assert!(
        actual.torii.kagemusha_commands.is_none(),
        "disabled offline cash must not activate command routes"
    );
}

fn offline_overlay(enabled: bool, malformed_subordinate: bool) -> Table {
    let mut offline = Table::from_iter([("enabled".into(), Value::Boolean(enabled))]);
    if malformed_subordinate {
        offline.insert(
            "escrow_accounts".into(),
            Value::String("not-an-escrow-map".into()),
        );
        offline.insert(
            "kagemusha_max_decoded_bytes".into(),
            Value::String("not-a-byte-budget".into()),
        );
    }
    Table::from_iter([(
        "settlement".into(),
        Value::Table(Table::from_iter([(
            "offline".into(),
            Value::Table(offline),
        )])),
    )])
}

#[test]
fn enabled_offline_profile_keeps_malformed_subordinates_strict() {
    let mut table = base_table();
    table.extend(offline_overlay(true, true));

    let error = actual::Root::from_toml_source(TomlSource::inline(table))
        .expect_err("enabled offline profile must validate subordinate types");
    let report = format!("{error:?}");
    assert!(
        report.contains("escrow_accounts") || report.contains("kagemusha_max_decoded_bytes"),
        "{report}"
    );
}

#[test]
fn zk_prover_scan_budget_must_fit_one_maximum_body() {
    let mut table = base_table();
    let torii = table
        .get_mut("torii")
        .and_then(Value::as_table_mut)
        .expect("torii table");
    let minimum = defaults::torii::ZK_PROVER_ATTACHMENT_BODY_MAX_BYTES_V1;
    torii.insert(
        "zk_prover_max_scan_bytes".into(),
        Value::Integer(i64::try_from(minimum - 1).expect("minimum fits TOML integer")),
    );

    let error = actual::Root::from_toml_source(TomlSource::inline(table))
        .expect_err("sub-body scan budget must fail closed");
    let report = format!("{error:?}");
    assert!(
        report.contains("zk_prover_max_scan_bytes must be at least"),
        "{report}"
    );

    let mut table = base_table();
    table
        .get_mut("torii")
        .and_then(Value::as_table_mut)
        .expect("torii table")
        .insert(
            "zk_prover_max_scan_bytes".into(),
            Value::Integer(i64::try_from(minimum).expect("minimum fits TOML integer")),
        );
    assert_eq!(
        load_root(table).torii.zk_prover_max_scan_bytes,
        minimum,
        "the closed minimum scan budget must remain valid"
    );
}

#[test]
fn zk_prover_scan_time_budget_must_allow_progress() {
    let mut table = base_table();
    table
        .get_mut("torii")
        .and_then(Value::as_table_mut)
        .expect("torii table")
        .insert("zk_prover_max_scan_millis".into(), Value::Integer(0));

    let error = actual::Root::from_toml_source(TomlSource::inline(table))
        .expect_err("zero scan time budget must fail closed");
    let report = format!("{error:?}");
    assert!(
        report.contains("zk_prover_max_scan_millis must be greater than zero"),
        "{report}"
    );
}

#[test]
fn disabled_kagemusha_commands_ignore_malformed_subordinates_when_offline_is_active() {
    let actual = actual::Root::from_toml_source(TomlSource::inline(table_with(
            include_str!("../../../tests/fixtures/user_parameters/disabled_kagemusha_commands_ignore_malformed_subordinates_when_offline_is_active_01.conf"),
        )))
        .expect("disabled command service must ignore dormant subordinate values");
    assert!(actual.settlement.offline.enabled);
    assert!(actual.torii.kagemusha_commands.is_none());
}

#[test]
fn enabled_kagemusha_commands_keep_malformed_subordinates_strict() {
    drop(
            actual::Root::from_toml_source(TomlSource::inline(table_with(
                include_str!("../../../tests/fixtures/user_parameters/enabled_kagemusha_commands_keep_malformed_subordinates_strict_01.conf"),
            )))
            .expect_err("enabled command service must validate subordinate types"),
        );
}

#[test]
fn ordered_sources_use_the_highest_precedence_offline_switch_before_rewrite() {
    let disabled_base_enabled_overlay = super::Root::read_and_complete(
        ConfigReader::new()
            .with_toml_source(TomlSource::inline({
                let mut table = base_table();
                table.extend(offline_overlay(false, true));
                table
            }))
            .with_toml_source(TomlSource::inline(offline_overlay(true, false))),
    );
    assert!(
        disabled_base_enabled_overlay.is_err(),
        "an enabled overlay must retain strict validation of inherited values"
    );

    let enabled_base_disabled_overlay = super::Root::read_and_complete(
        ConfigReader::new()
            .with_toml_source(TomlSource::inline({
                let mut table = base_table();
                table.extend(offline_overlay(true, true));
                table
            }))
            .with_toml_source(TomlSource::inline(offline_overlay(false, false))),
    )
    .expect("a disabled overlay must canonicalize the inherited dormant subtree")
    .parse()
    .expect("canonical disabled profile must parse");
    assert!(!enabled_base_disabled_overlay.settlement.offline.enabled);
}

#[test]
fn absent_offline_switch_does_not_mask_malformed_settlement_parent() {
    let mut table = base_table();
    table.insert(
        "settlement".into(),
        Value::String("not-a-settlement-table".into()),
    );

    let error = actual::Root::from_toml_source(TomlSource::inline(table))
        .expect_err("a malformed settlement namespace must remain strict");
    assert!(format!("{error:?}").contains("settlement"));
}

fn sorafs_table_mut(table: &mut Table) -> &mut Table {
    table
        .entry("sorafs")
        .or_insert_with(|| Value::Table(Table::new()))
        .as_table_mut()
        .expect("sorafs table")
}

#[test]
fn top_level_sorafs_policy_override_reaches_actual_config() {
    let mut table = base_table();
    let sorafs = sorafs_table_mut(&mut table);
    let appeal_finance = sorafs
        .entry("appeal_finance_settlement")
        .or_insert_with(|| Value::Table(Table::new()))
        .as_table_mut()
        .expect("appeal finance table");
    appeal_finance.insert("worker_max_retry_attempts".into(), Value::Integer(17));

    let actual = load_root(table);
    assert_eq!(
        actual
            .torii
            .sorafs_appeal_finance_settlement
            .worker_max_retry_attempts,
        17
    );
}

#[test]
fn legacy_torii_sorafs_config_path_is_rejected() {
    let mut table = base_table();
    let torii = table
        .get_mut("torii")
        .and_then(Value::as_table_mut)
        .expect("torii table");
    let mut appeal_finance = Table::new();
    appeal_finance.insert("worker_max_retry_attempts".into(), Value::Integer(17));
    let mut legacy_sorafs = Table::new();
    legacy_sorafs.insert(
        "appeal_finance_settlement".into(),
        Value::Table(appeal_finance),
    );
    torii.insert("sorafs".into(), Value::Table(legacy_sorafs));

    let error = ConfigReader::new()
        .with_toml_source(TomlSource::inline(table))
        .read_and_complete::<super::Root>()
        .expect_err("legacy torii.sorafs path must be unknown");
    assert!(
        format!("{error:?}").contains("sorafs"),
        "unexpected legacy-path error: {error:?}"
    );
}

#[test]
fn retired_settlement_repo_config_is_rejected() {
    let mut table = base_table();
    let settlement = table
        .entry("settlement")
        .or_insert_with(|| Value::Table(Table::new()))
        .as_table_mut()
        .expect("settlement table");
    settlement.insert(
        "repo".into(),
        Value::Table(Table::from_iter([(
            "default_haircut_bps".into(),
            Value::Integer(1_500),
        )])),
    );

    let error = ConfigReader::new()
        .with_toml_source(TomlSource::inline(table))
        .read_and_complete::<super::Root>()
        .expect_err("retired settlement.repo configuration must be unknown");
    assert!(
        format!("{error:?}").contains("repo"),
        "unexpected retired-config error: {error:?}"
    );
}

fn nexus_table_mut(table: &mut Table) -> &mut Table {
    table
        .entry("nexus")
        .or_insert_with(|| Value::Table(Table::new()))
        .as_table_mut()
        .expect("nexus table")
}

fn set_valid_autoscale_defaults(nexus: &mut Table) {
    let mut autoscale = Table::new();
    autoscale.insert("enabled".into(), Value::Boolean(true));
    autoscale.insert("min_lanes".into(), Value::Integer(1));
    autoscale.insert("max_lanes".into(), Value::Integer(3));
    autoscale.insert("target_block_ms".into(), Value::Integer(1_000));
    autoscale.insert("scale_out_latency_ratio".into(), Value::Float(2.0));
    autoscale.insert("scale_in_latency_ratio".into(), Value::Float(0.5));
    autoscale.insert("scale_out_utilization_ratio".into(), Value::Float(0.8));
    autoscale.insert("scale_in_utilization_ratio".into(), Value::Float(0.2));
    autoscale.insert("scale_out_window_blocks".into(), Value::Integer(2));
    autoscale.insert("scale_in_window_blocks".into(), Value::Integer(2));
    autoscale.insert("cooldown_blocks".into(), Value::Integer(1));
    autoscale.insert("per_lane_target_tps".into(), Value::Integer(100));
    nexus.insert("autoscale".into(), Value::Table(autoscale));
}

fn set_lane_count(nexus: &mut Table, lane_count: i64) {
    nexus.insert("lane_count".into(), Value::Integer(lane_count));
}

fn lane_descriptor(index: i64, alias: &str) -> Value {
    let mut lane = Table::new();
    lane.insert("index".into(), Value::Integer(index));
    lane.insert("alias".into(), Value::String(alias.to_owned()));
    lane.insert("metadata".into(), Value::Table(Table::new()));
    Value::Table(lane)
}

fn routing_policy_table(default_lane: i64) -> Value {
    let mut routing = Table::new();
    routing.insert("default_lane".into(), Value::Integer(default_lane));
    routing.insert("rules".into(), Value::Array(Vec::new()));
    Value::Table(routing)
}

fn checked_onboarding_authority_ed25519_key_fixture() -> iroha_crypto::KeyPair {
    iroha_crypto::KeyPair::try_random_with_algorithm(iroha_crypto::Algorithm::Ed25519)
        .expect("generate checked onboarding authority Ed25519 key fixture")
}

#[test]
fn nexus_lane_catalog_rejects_unimplemented_kzg_proof_scheme() {
    let mut table = base_table();
    let nexus = nexus_table_mut(&mut table);
    let mut lane = lane_descriptor(0, "default");
    lane.as_table_mut()
        .expect("lane descriptor table")
        .insert("proof_scheme".into(), Value::String("kzg_bls12_381".into()));
    nexus.insert("lane_catalog".into(), Value::Array(vec![lane]));

    let error = actual::Root::from_toml_source(TomlSource::inline(table))
        .expect_err("V1 configuration must reject KZG");
    let report = format!("{error:?}");
    assert!(
        report.contains("V1 supports only `merkle_sha256`")
            && report.contains("separately reviewed future protocol version"),
        "{report}"
    );
}

#[test]
fn onboarding_authority_fixture_uses_checked_ed25519_key_generation() {
    let key_pair = checked_onboarding_authority_ed25519_key_fixture();
    let algorithm = key_pair
        .public_key()
        .try_algorithm()
        .expect("onboarding authority fixture key advertises a valid algorithm");

    assert_eq!(algorithm, iroha_crypto::Algorithm::Ed25519);
}

#[test]
fn nexus_autoscale_parse_rejects_enabled_autoscale_when_nexus_disabled() {
    let mut table = base_table();
    let nexus = nexus_table_mut(&mut table);
    nexus.insert("enabled".into(), Value::Boolean(false));
    set_valid_autoscale_defaults(nexus);

    let error = actual::Root::from_toml_source(TomlSource::inline(table))
        .expect_err("autoscale cannot be enabled while Nexus is disabled");
    let report = format!("{error:?}");
    assert!(
        report.contains("nexus.autoscale.enabled requires nexus.enabled = true"),
        "{report}"
    );
}

#[test]
fn nexus_autoscale_parse_rejects_lanes_inside_or_above_elastic_range() {
    let cases: [(&str, &[(i64, &str)], Option<i64>, &str); 3] = [
        (
            "default inside",
            &[(0, "default"), (1, "manual-one"), (3, "governance")],
            Some(1),
            "default_lane 1 must be below nexus.autoscale.min_lanes 1",
        ),
        (
            "default above",
            &[(0, "default"), (3, "governance")],
            Some(3),
            "default_lane 3 must be below nexus.autoscale.min_lanes 1",
        ),
        (
            "manual inside",
            &[(0, "default"), (1, "manual-one"), (3, "governance")],
            None,
            "lane 1 is inside reserved autoscale elastic lane id range [1, 3)",
        ),
    ];
    for (name, lanes, default_lane, expected) in cases {
        let mut table = base_table();
        let nexus = nexus_table_mut(&mut table);
        nexus.insert("enabled".into(), Value::Boolean(true));
        set_valid_autoscale_defaults(nexus);
        set_lane_count(nexus, 4);
        nexus.insert(
            "lane_catalog".into(),
            Value::Array(
                lanes
                    .iter()
                    .map(|(index, alias)| lane_descriptor(*index, alias))
                    .collect(),
            ),
        );
        if let Some(default_lane) = default_lane {
            nexus.insert("routing_policy".into(), routing_policy_table(default_lane));
        }
        let report = format!(
            "{:?}",
            actual::Root::from_toml_source(TomlSource::inline(table))
                .expect_err("invalid autoscale lane layout must fail")
        );
        assert!(report.contains(expected), "autoscale case {name}: {report}");
    }
}

#[test]
fn nexus_autoscale_parse_rejects_every_reserved_metadata_key() {
    for (key, value) in [
        ("autoscale.managed", "true"),
        ("autoscale.created_height", "42"),
        ("autoscale.drain_state", "forged"),
        ("autoscale.committee_v1", "forged"),
    ] {
        let mut table = base_table();
        let nexus = nexus_table_mut(&mut table);
        nexus.insert("enabled".into(), Value::Boolean(true));
        set_valid_autoscale_defaults(nexus);
        set_lane_count(nexus, 4);
        let mut default_lane = lane_descriptor(0, "default");
        default_lane
            .as_table_mut()
            .unwrap()
            .get_mut("metadata")
            .and_then(Value::as_table_mut)
            .unwrap()
            .insert(key.to_owned(), Value::String(value.to_owned()));
        nexus.insert(
            "lane_catalog".into(),
            Value::Array(vec![default_lane, lane_descriptor(3, "governance")]),
        );

        let report = format!(
            "{:?}",
            actual::Root::from_toml_source(TomlSource::inline(table))
                .expect_err("reserved autoscale metadata must fail")
        );
        assert!(
            report.contains(&format!(
                "metadata key `{key}` is reserved for the consensus autoscaler"
            )),
            "reserved metadata case {key}: {report}"
        );
    }
}

struct OnboardingKeyFile(PathBuf);

impl OnboardingKeyFile {
    fn new(key_pair: &KeyPair) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT_FILE: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "iroha-config-onboarding-{}-{}.key",
            std::process::id(),
            NEXT_FILE.fetch_add(1, Ordering::Relaxed)
        ));
        let encoded = ExposedPrivateKey(key_pair.private_key().clone())
            .try_to_multihash_string()
            .expect("encode onboarding test private key");
        fs::write(&path, format!("{encoded}\n")).expect("write onboarding test key file");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for OnboardingKeyFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn onboarding_credential(id: &str, scope_key: &str, scope_value: &str, token_hash: &str) -> Value {
    let mut scope = Table::new();
    scope.insert(scope_key.into(), Value::String(scope_value.to_owned()));
    let mut credential = Table::new();
    credential.insert("id".into(), Value::String(id.to_owned()));
    credential.insert("scope".into(), Value::Table(scope));
    credential.insert("token_hash".into(), Value::String(token_hash.to_owned()));
    Value::Table(credential)
}

fn table_with_account_onboarding(key_pair: &KeyPair, key_file: &Path) -> Table {
    let authority = AccountId::new(key_pair.public_key().clone());
    table_with(&format!(
        r#"
[torii.account_onboarding]
authority = "{authority}"
private_key_file = "{}"
lease_term_years = 2
additional_permissions = ["CanManagePeers"]
fee_sponsor_program_id = "{authority}/retail"
credentials = [
  {{ id = "local-domain", scope = {{ domain = "wonderland.universal" }}, token_hash = "blake3:{}" }},
  {{ id = "local-dataspace", scope = {{ dataspace = "universal" }}, token_hash = "blake3:{}" }},
]

[torii.account_onboarding.auto_renew]
term_years = 2
max_amount = "25"
renew_before_expiry_ms = 86400000
retry_backoff_ms = 3600000
max_failures = 5
"#,
        key_file.display(),
        "ab".repeat(32),
        "cd".repeat(32),
    ))
}

#[test]
fn account_onboarding_absence_disables_it() {
    let actual = load_user_root(base_table())
        .parse()
        .expect("parse config without onboarding");
    assert!(actual.torii.account_onboarding.is_none());
}

#[test]
fn account_onboarding_parses_structural_credentials_and_native_auto_renew() {
    let key_pair = checked_onboarding_authority_ed25519_key_fixture();
    let key_file = OnboardingKeyFile::new(&key_pair);
    let actual = load_user_root(table_with_account_onboarding(&key_pair, key_file.path()))
        .parse()
        .expect("parse structural account onboarding");
    let onboarding = actual
        .torii
        .account_onboarding
        .expect("account onboarding configured");

    assert_eq!(
        onboarding.authority,
        AccountId::new(key_pair.public_key().clone())
    );
    assert_eq!(onboarding.private_key_file, key_file.path());
    assert_eq!(onboarding.signer, key_pair);
    assert_eq!(onboarding.lease_term_years.get(), 2);
    assert_eq!(
        onboarding.additional_permissions,
        vec![Name::from_str("CanManagePeers").expect("permission name")]
    );
    assert_eq!(onboarding.credentials.len(), 2);
    assert!(matches!(
        onboarding.credentials[0].scope,
        actual::AccountOnboardingCredentialScope::Domain(ref domain)
            if domain.to_string() == "wonderland.universal"
    ));
    assert!(matches!(
        onboarding.credentials[1].scope,
        actual::AccountOnboardingCredentialScope::Dataspace(ref dataspace)
            if dataspace.as_ref() == "universal"
    ));
    assert_eq!(onboarding.credentials[0].token_hash, [0xab; 32]);
    assert_eq!(onboarding.credentials[1].token_hash, [0xcd; 32]);
    let auto_renew = onboarding.auto_renew.expect("native auto-renew configured");
    assert_eq!(auto_renew.term_years.get(), 2);
    assert_eq!(auto_renew.max_amount, Quantity::from(25_u32));
    assert_eq!(
        auto_renew.renew_before_expiry,
        Duration::from_millis(86_400_000)
    );
    assert_eq!(auto_renew.retry_backoff, Duration::from_millis(3_600_000));
    assert_eq!(auto_renew.max_failures.get(), 5);
}

#[test]
fn account_onboarding_retains_distinct_credentials_for_the_same_scope() {
    let key_pair = checked_onboarding_authority_ed25519_key_fixture();
    let key_file = OnboardingKeyFile::new(&key_pair);
    let mut table = table_with_account_onboarding(&key_pair, key_file.path());
    table
        .get_mut("torii")
        .and_then(Value::as_table_mut)
        .and_then(|torii| torii.get_mut("account_onboarding"))
        .and_then(Value::as_table_mut)
        .and_then(|onboarding| onboarding.get_mut("credentials"))
        .and_then(Value::as_array_mut)
        .expect("onboarding credentials")
        .push(onboarding_credential(
            "backup-domain",
            "domain",
            "wonderland.universal",
            &format!("blake3:{}", "ef".repeat(32)),
        ));

    let actual = load_user_root(table)
        .parse()
        .expect("same-scope credentials with distinct identities and digests are valid");
    let credentials = actual
        .torii
        .account_onboarding
        .expect("account onboarding configured")
        .credentials;

    assert_eq!(credentials.len(), 3);
    assert_eq!(credentials[0].scope, credentials[2].scope);
    assert_eq!(credentials[2].token_hash, [0xef; 32]);
}

#[test]
fn account_onboarding_rejects_auto_renew_window_as_long_as_term() {
    let key_pair = checked_onboarding_authority_ed25519_key_fixture();
    let key_file = OnboardingKeyFile::new(&key_pair);
    let mut table = table_with_account_onboarding(&key_pair, key_file.path());
    let auto_renew = table
        .get_mut("torii")
        .and_then(Value::as_table_mut)
        .and_then(|torii| torii.get_mut("account_onboarding"))
        .and_then(Value::as_table_mut)
        .and_then(|onboarding| onboarding.get_mut("auto_renew"))
        .and_then(Value::as_table_mut)
        .expect("account onboarding auto-renew table");
    auto_renew.insert("term_years".into(), Value::Integer(1));
    auto_renew.insert(
        "renew_before_expiry_ms".into(),
        Value::Integer(
            i64::try_from(iroha_data_model::alias_setup::ALIAS_LEASE_YEAR_MS)
                .expect("lease year fits TOML integer"),
        ),
    );

    let error = load_user_root(table)
        .parse()
        .expect_err("repeated-charge auto-renew timing must fail config validation");
    assert!(
        format!("{error:?}").contains(
            "auto_renew.renew_before_expiry_ms must be shorter than the 31536000000ms renewal term"
        ),
        "{error:?}"
    );
}

#[test]
fn account_onboarding_aggregates_independent_validation_failures() {
    let digest = format!("blake3:{}", "ab".repeat(32));
    let error = load_user_root(table_with(&format!(
            r#"
[torii.account_onboarding]
authority = "not-an-account"
private_key_file = "/definitely/missing/onboarding.key"
lease_term_years = 0
additional_permissions = ["CanDoThing", "CanDoThing", ""]
fee_sponsor_program_id = "not-a-program"
credentials = [
  {{ id = "duplicate", scope = {{ domain = "HBL.sbp", dataspace = "universal" }}, token_hash = "not-a-digest" }},
  {{ id = "duplicate", scope = {{}}, token_hash = "{digest}" }},
  {{ id = "third", scope = {{ domain = "HBL.sbp" }}, token_hash = "{digest}" }},
]

[torii.account_onboarding.auto_renew]
term_years = 0
max_amount = "-1"
renew_before_expiry_ms = 0
retry_backoff_ms = 0
max_failures = 0
"#
        )))
            .parse()
            .expect_err("all invalid onboarding fields must be reported");
    let report = format!("{error:?}");
    for expected in [
        "authority must be a canonical domainless AccountId",
        "failed to read torii.account_onboarding.private_key_file",
        "lease_term_years must be greater than zero",
        "credentials[0].scope must not set both",
        "credentials[0].token_hash must use",
        "credentials[1].id `duplicate` is duplicated",
        "credentials[1].scope must set exactly one",
        "credentials[2].scope.domain must use canonical form",
        "credentials[2].token_hash reuses another credential digest",
        "additional_permissions[0] `CanDoThing` is not a supported unscoped default permission",
        "additional_permissions[1] `CanDoThing` is duplicated",
        "additional_permissions[2] is not a valid permission name",
        "fee_sponsor_program_id is invalid",
        "auto_renew.term_years must be greater than zero",
        "auto_renew.max_amount must be greater than zero",
        "auto_renew.renew_before_expiry_ms must be greater than zero",
        "auto_renew.retry_backoff_ms must be greater than zero",
        "auto_renew.max_failures must be greater than zero",
    ] {
        assert!(
            report.contains(expected),
            "missing `{expected}` in {report}"
        );
    }
}

#[test]
fn account_onboarding_rejects_signer_authority_mismatch() {
    let signer = checked_onboarding_authority_ed25519_key_fixture();
    let other_authority = checked_onboarding_authority_ed25519_key_fixture();
    let key_file = OnboardingKeyFile::new(&signer);
    let mut table = table_with_account_onboarding(&signer, key_file.path());
    table
        .get_mut("torii")
        .and_then(Value::as_table_mut)
        .and_then(|torii| torii.get_mut("account_onboarding"))
        .and_then(Value::as_table_mut)
        .expect("account onboarding table")
        .insert(
            "authority".into(),
            Value::String(AccountId::new(other_authority.public_key().clone()).to_string()),
        );

    let error = load_user_root(table)
        .parse()
        .expect_err("mismatched signer must fail closed");
    assert!(
        format!("{error:?}").contains("signer does not match authority"),
        "{error:?}"
    );
}

#[test]
fn account_onboarding_requires_at_least_one_credential() {
    let key_pair = checked_onboarding_authority_ed25519_key_fixture();
    let key_file = OnboardingKeyFile::new(&key_pair);
    let mut table = table_with_account_onboarding(&key_pair, key_file.path());
    table
        .get_mut("torii")
        .and_then(Value::as_table_mut)
        .and_then(|torii| torii.get_mut("account_onboarding"))
        .and_then(Value::as_table_mut)
        .expect("account onboarding table")
        .insert("credentials".into(), Value::Array(Vec::new()));

    let error = load_user_root(table)
        .parse()
        .expect_err("empty credentials must fail closed");
    assert!(
        format!("{error:?}").contains("credentials must contain at least one credential"),
        "{error:?}"
    );
}

#[test]
fn account_onboarding_rejects_legacy_and_secret_bearing_fields() {
    let mut legacy_table = base_table();
    legacy_table
        .get_mut("torii")
        .and_then(Value::as_table_mut)
        .expect("torii table")
        .insert("onboarding".into(), Value::Table(Table::new()));
    let legacy_error = actual::Root::from_toml_source(TomlSource::inline(legacy_table))
        .expect_err("legacy onboarding table must be unknown");
    assert!(format!("{legacy_error:?}").contains("onboarding"));

    let key_pair = checked_onboarding_authority_ed25519_key_fixture();
    let key_file = OnboardingKeyFile::new(&key_pair);
    let mut secret_table = table_with_account_onboarding(&key_pair, key_file.path());
    let onboarding = secret_table
        .get_mut("torii")
        .and_then(Value::as_table_mut)
        .and_then(|torii| torii.get_mut("account_onboarding"))
        .and_then(Value::as_table_mut)
        .expect("account onboarding table");
    onboarding.insert(
        "private_key".into(),
        Value::String("must-not-be-accepted".to_owned()),
    );
    onboarding
        .get_mut("credentials")
        .and_then(Value::as_array_mut)
        .and_then(|credentials| credentials.first_mut())
        .and_then(Value::as_table_mut)
        .expect("first credential")
        .insert("token".into(), Value::String("raw-secret".to_owned()));
    let secret_error = actual::Root::from_toml_source(TomlSource::inline(secret_table))
        .expect_err("inline private keys and raw tokens must be unknown");
    let report = format!("{secret_error:?}");
    assert!(report.contains("private_key"), "{report}");
    assert!(report.contains("token"), "{report}");
    assert!(!report.contains("raw-secret"), "secret leaked in {report}");
}

#[test]
fn sorafs_publish_discovery_defaults_empty() {
    let actual = load_root(base_table());
    assert!(
        actual
            .torii
            .sorafs_discovery
            .publish
            .gateway_base_url
            .is_none()
    );
    assert!(
        actual
            .torii
            .sorafs_discovery
            .publish
            .pin_torii_urls
            .is_empty()
    );
}

#[test]
fn sorafs_publish_discovery_config_parses() {
    let mut table = base_table();
    let sorafs: Table = toml::from_str(include_str!(
        "../../../tests/fixtures/user_parameters/sorafs_publish_discovery_config_parses_01.conf"
    ))
    .expect("parse sorafs publish discovery");
    table.insert("sorafs".into(), Value::Table(sorafs));

    let actual = load_root(table);
    let publish = actual.torii.sorafs_discovery.publish;
    assert_eq!(
        publish.gateway_base_url.as_deref(),
        Some("https://taira.sora.org")
    );
    assert_eq!(
        publish.pin_torii_urls,
        vec![
            "https://taira-validator-1.sora.org".to_string(),
            "https://taira-validator-2.sora.org".to_string()
        ]
    );
}

#[test]
fn sorafs_gateway_rejects_all_removed_local_denylist_keys() {
    let removed_keys = [
        ("path", Value::String("./denylist.json".to_owned())),
        (
            "catalog_path",
            Value::String("./denylist-catalog.json".to_owned()),
        ),
        (
            "opt_out_packs",
            Value::Array(vec![Value::String("regional-pack".to_owned())]),
        ),
        (
            "extra_packs",
            Value::Array(vec![Value::String("local-pack".to_owned())]),
        ),
        ("jurisdiction", Value::String("ae".to_owned())),
        ("standard_ttl", Value::String("180d".to_owned())),
        ("emergency_ttl", Value::String("30d".to_owned())),
        ("emergency_review_window", Value::String("7d".to_owned())),
        ("require_governance_reference", Value::Boolean(true)),
    ];

    for (removed_key, removed_value) in removed_keys {
        let mut table = base_table();
        let mut denylist = Table::new();
        denylist.insert(removed_key.to_owned(), removed_value);
        let mut gateway = Table::new();
        gateway.insert("denylist".to_owned(), Value::Table(denylist));
        let mut sorafs = Table::new();
        sorafs.insert("gateway".to_owned(), Value::Table(gateway));
        table.insert("sorafs".to_owned(), Value::Table(sorafs));

        let error = actual::Root::from_toml_source(TomlSource::inline(table))
            .expect_err("removed local gateway denylist key must not parse");
        let report = format!("{error:?}");
        assert!(
            report.contains("denylist"),
            "removed sorafs.gateway.denylist.{removed_key} produced an unrelated error: {report}"
        );
    }
}

#[test]
fn sorafs_storage_rejects_removed_local_orderbook_policy() {
    let mut table = base_table();
    let sorafs: Table = toml::from_str(
            include_str!("../../../tests/fixtures/user_parameters/sorafs_storage_rejects_removed_local_orderbook_policy_01.conf"),
        )
        .expect("parse sorafs orderbook policy");
    table.insert("sorafs".into(), Value::Table(sorafs));

    assert!(
        std::panic::catch_unwind(|| load_root(table)).is_err(),
        "removed process-local orderbook policy must not be accepted"
    );
}

fn assert_orderbook_workers_eq(
    actual: actual::SorafsOrderbookWorker,
    expected: actual::SorafsOrderbookWorker,
) {
    assert_eq!(actual.enabled, expected.enabled);
    assert_eq!(actual.scan_interval, expected.scan_interval);
    assert_eq!(actual.match_batch_limit, expected.match_batch_limit);
    assert_eq!(
        actual.maintenance_batch_limit,
        expected.maintenance_batch_limit
    );
    assert_eq!(actual.max_pending, expected.max_pending);
    assert_eq!(actual.max_completed, expected.max_completed);
    assert_eq!(actual.max_dead_letters, expected.max_dead_letters);
    assert_eq!(actual.max_attempts, expected.max_attempts);
    assert_eq!(
        actual.checkpoint_max_bytes.0,
        expected.checkpoint_max_bytes.0
    );
}

#[test]
fn sorafs_orderbook_worker_defaults_are_operational_only_and_bounded() {
    use defaults::sorafs::storage::orderbook_worker as worker_defaults;

    let worker = load_root(base_table())
        .torii
        .sorafs_storage
        .orderbook_worker;
    assert_orderbook_workers_eq(worker, actual::SorafsOrderbookWorker::default());
    assert!(!worker.enabled);
    assert_eq!(
        worker.scan_interval,
        Duration::from_millis(worker_defaults::SCAN_INTERVAL_MS.get())
    );
    assert!(worker.match_batch_limit <= ORDERBOOK_MAX_FILLS_PER_EXECUTION_V1);
    assert!(worker.maintenance_batch_limit <= ORDERBOOK_MAX_MAINTENANCE_ITEMS_V1);
    assert!(worker.max_pending <= worker_defaults::MAX_PENDING_LIMIT);
    assert!(worker.max_completed <= worker_defaults::MAX_COMPLETED_LIMIT);
    assert!(worker.max_dead_letters <= worker_defaults::MAX_DEAD_LETTERS_LIMIT);
    assert!(worker.max_attempts <= worker_defaults::MAX_ATTEMPTS_LIMIT);
    assert!(
        (worker_defaults::CHECKPOINT_MIN_BYTES..=worker_defaults::CHECKPOINT_MAX_BYTES_LIMIT)
            .contains(&worker.checkpoint_max_bytes.0)
    );
}

#[test]
fn sorafs_orderbook_worker_accepts_exact_resource_boundaries_without_storage_provider() {
    use defaults::sorafs::storage::orderbook_worker as worker_defaults;

    let mut table = base_table();
    let sorafs: Table = toml::from_str(&format!(
        r"
[storage]
enabled = false

[storage.orderbook_worker]
enabled = true
scan_interval_ms = {}
match_batch_limit = {}
maintenance_batch_limit = {}
max_pending = {}
max_completed = {}
max_dead_letters = {}
max_attempts = {}
checkpoint_max_bytes = {}
",
        worker_defaults::SCAN_INTERVAL_MIN_MS,
        ORDERBOOK_MAX_FILLS_PER_EXECUTION_V1,
        ORDERBOOK_MAX_MAINTENANCE_ITEMS_V1,
        worker_defaults::MAX_PENDING_LIMIT,
        worker_defaults::MAX_COMPLETED_LIMIT,
        worker_defaults::MAX_DEAD_LETTERS_LIMIT,
        worker_defaults::MAX_ATTEMPTS_LIMIT,
        worker_defaults::CHECKPOINT_MIN_BYTES,
    ))
    .expect("parse bounded orderbook worker policy");
    table.insert("sorafs".into(), Value::Table(sorafs));

    let storage = load_root(table).torii.sorafs_storage;
    assert!(!storage.enabled);
    assert_orderbook_workers_eq(
        storage.orderbook_worker,
        actual::SorafsOrderbookWorker {
            enabled: true,
            scan_interval: Duration::from_millis(worker_defaults::SCAN_INTERVAL_MIN_MS),
            match_batch_limit: ORDERBOOK_MAX_FILLS_PER_EXECUTION_V1,
            maintenance_batch_limit: ORDERBOOK_MAX_MAINTENANCE_ITEMS_V1,
            max_pending: worker_defaults::MAX_PENDING_LIMIT,
            max_completed: worker_defaults::MAX_COMPLETED_LIMIT,
            max_dead_letters: worker_defaults::MAX_DEAD_LETTERS_LIMIT,
            max_attempts: worker_defaults::MAX_ATTEMPTS_LIMIT,
            checkpoint_max_bytes: Bytes(worker_defaults::CHECKPOINT_MIN_BYTES),
        },
    );
}

#[test]
fn sorafs_orderbook_worker_rejects_zero_and_excessive_resource_bounds() {
    use defaults::sorafs::storage::orderbook_worker as worker_defaults;

    let invalid_fields = [
        "scan_interval_ms = 0".to_owned(),
        format!(
            "scan_interval_ms = {}",
            worker_defaults::SCAN_INTERVAL_MIN_MS - 1
        ),
        format!(
            "scan_interval_ms = {}",
            worker_defaults::SCAN_INTERVAL_MAX_MS + 1
        ),
        format!(
            "match_batch_limit = {}",
            ORDERBOOK_MAX_FILLS_PER_EXECUTION_V1 + 1
        ),
        format!(
            "maintenance_batch_limit = {}",
            ORDERBOOK_MAX_MAINTENANCE_ITEMS_V1 + 1
        ),
        format!("max_pending = {}", worker_defaults::MAX_PENDING_LIMIT + 1),
        format!(
            "max_completed = {}",
            worker_defaults::MAX_COMPLETED_LIMIT + 1
        ),
        format!(
            "max_dead_letters = {}",
            worker_defaults::MAX_DEAD_LETTERS_LIMIT + 1
        ),
        format!("max_attempts = {}", worker_defaults::MAX_ATTEMPTS_LIMIT + 1),
        format!(
            "checkpoint_max_bytes = {}",
            worker_defaults::CHECKPOINT_MIN_BYTES - 1
        ),
        format!(
            "checkpoint_max_bytes = {}",
            worker_defaults::CHECKPOINT_MAX_BYTES_LIMIT + 1
        ),
    ];

    for invalid_field in invalid_fields {
        let mut table = base_table();
        let sorafs: Table =
            toml::from_str(&format!("[storage.orderbook_worker]\n{invalid_field}\n"))
                .expect("parse invalid orderbook worker fixture");
        table.insert("sorafs".into(), Value::Table(sorafs));
        assert_root_rejected(
            table,
            &format!("accepted invalid orderbook worker field: {invalid_field}"),
        );
    }
}

fn assert_reserve_workers_eq(
    actual: actual::SorafsReserveWorker,
    expected: actual::SorafsReserveWorker,
) {
    assert_eq!(actual.enabled, expected.enabled);
    assert_eq!(actual.scan_interval, expected.scan_interval);
    assert_eq!(actual.scan_batch_limit, expected.scan_batch_limit);
    assert_eq!(actual.max_pending, expected.max_pending);
    assert_eq!(actual.max_completed, expected.max_completed);
    assert_eq!(actual.max_dead_letters, expected.max_dead_letters);
    assert_eq!(actual.max_attempts, expected.max_attempts);
    assert_eq!(
        actual.checkpoint_max_bytes.0,
        expected.checkpoint_max_bytes.0
    );
}

#[test]
fn sorafs_reserve_worker_defaults_are_operational_only_and_bounded() {
    use defaults::sorafs::storage::reserve_worker as worker_defaults;

    let worker = load_root(base_table()).torii.sorafs_storage.reserve_worker;
    assert_reserve_workers_eq(worker, actual::SorafsReserveWorker::default());
    assert!(!worker.enabled);
    assert_eq!(
        worker.scan_interval,
        Duration::from_millis(worker_defaults::SCAN_INTERVAL_MS.get())
    );
    assert!(worker.scan_batch_limit <= worker_defaults::SCAN_BATCH_LIMIT_MAX);
    assert!(worker.max_pending <= worker_defaults::MAX_PENDING_LIMIT);
    assert!(worker.max_completed <= worker_defaults::MAX_COMPLETED_LIMIT);
    assert!(worker.max_dead_letters <= worker_defaults::MAX_DEAD_LETTERS_LIMIT);
    assert!(worker.max_attempts <= worker_defaults::MAX_ATTEMPTS_LIMIT);
    assert!(
        (worker_defaults::CHECKPOINT_MIN_BYTES..=worker_defaults::CHECKPOINT_MAX_BYTES_LIMIT)
            .contains(&worker.checkpoint_max_bytes.0)
    );
}

#[test]
fn sorafs_reserve_worker_accepts_exact_resource_boundaries_without_storage_provider() {
    use defaults::sorafs::storage::reserve_worker as worker_defaults;

    let mut table = base_table();
    let sorafs: Table = toml::from_str(&format!(
        r"
[storage]
enabled = false

[storage.reserve_worker]
enabled = true
scan_interval_ms = {}
scan_batch_limit = {}
max_pending = {}
max_completed = {}
max_dead_letters = {}
max_attempts = {}
checkpoint_max_bytes = {}
",
        worker_defaults::SCAN_INTERVAL_MIN_MS,
        worker_defaults::SCAN_BATCH_LIMIT_MAX,
        worker_defaults::MAX_PENDING_LIMIT,
        worker_defaults::MAX_COMPLETED_LIMIT,
        worker_defaults::MAX_DEAD_LETTERS_LIMIT,
        worker_defaults::MAX_ATTEMPTS_LIMIT,
        worker_defaults::CHECKPOINT_MIN_BYTES,
    ))
    .expect("parse bounded reserve worker policy");
    table.insert("sorafs".into(), Value::Table(sorafs));

    let storage = load_root(table).torii.sorafs_storage;
    assert!(!storage.enabled);
    assert_reserve_workers_eq(
        storage.reserve_worker,
        actual::SorafsReserveWorker {
            enabled: true,
            scan_interval: Duration::from_millis(worker_defaults::SCAN_INTERVAL_MIN_MS),
            scan_batch_limit: worker_defaults::SCAN_BATCH_LIMIT_MAX,
            max_pending: worker_defaults::MAX_PENDING_LIMIT,
            max_completed: worker_defaults::MAX_COMPLETED_LIMIT,
            max_dead_letters: worker_defaults::MAX_DEAD_LETTERS_LIMIT,
            max_attempts: worker_defaults::MAX_ATTEMPTS_LIMIT,
            checkpoint_max_bytes: Bytes(worker_defaults::CHECKPOINT_MIN_BYTES),
        },
    );
}

#[test]
fn sorafs_reserve_worker_rejects_zero_and_excessive_resource_bounds() {
    use defaults::sorafs::storage::reserve_worker as worker_defaults;

    let invalid_fields = [
        "scan_interval_ms = 0".to_owned(),
        format!(
            "scan_interval_ms = {}",
            worker_defaults::SCAN_INTERVAL_MIN_MS - 1
        ),
        format!(
            "scan_interval_ms = {}",
            worker_defaults::SCAN_INTERVAL_MAX_MS + 1
        ),
        "scan_batch_limit = 0".to_owned(),
        format!(
            "scan_batch_limit = {}",
            worker_defaults::SCAN_BATCH_LIMIT_MAX + 1
        ),
        "max_pending = 0".to_owned(),
        format!("max_pending = {}", worker_defaults::MAX_PENDING_LIMIT + 1),
        "max_completed = 0".to_owned(),
        format!(
            "max_completed = {}",
            worker_defaults::MAX_COMPLETED_LIMIT + 1
        ),
        "max_dead_letters = 0".to_owned(),
        format!(
            "max_dead_letters = {}",
            worker_defaults::MAX_DEAD_LETTERS_LIMIT + 1
        ),
        "max_attempts = 0".to_owned(),
        format!("max_attempts = {}", worker_defaults::MAX_ATTEMPTS_LIMIT + 1),
        format!(
            "checkpoint_max_bytes = {}",
            worker_defaults::CHECKPOINT_MIN_BYTES - 1
        ),
        format!(
            "checkpoint_max_bytes = {}",
            worker_defaults::CHECKPOINT_MAX_BYTES_LIMIT + 1
        ),
    ];

    for invalid_field in invalid_fields {
        let mut table = base_table();
        let sorafs: Table = toml::from_str(&format!("[storage.reserve_worker]\n{invalid_field}\n"))
            .expect("parse invalid reserve worker fixture");
        table.insert("sorafs".into(), Value::Table(sorafs));
        assert_root_rejected(
            table,
            &format!("accepted invalid reserve worker field: {invalid_field}"),
        );
    }
}

#[test]
fn sorafs_storage_hedging_billing_policy_path_parses() {
    let mut table = base_table();
    let sorafs: Table = toml::from_str(
            include_str!("../../../tests/fixtures/user_parameters/sorafs_storage_hedging_billing_policy_path_parses_01.conf"),
        )
        .expect("parse SoraFS hedging/billing trust-policy path");
    table.insert("sorafs".into(), Value::Table(sorafs));

    let actual = load_root(table).torii.sorafs_storage;
    assert_eq!(
        actual.hedging_feed_trust_policy_path,
        Some(PathBuf::from("/run/iroha/sorafs-hedging-policy.to"))
    );
}

#[test]
fn sorafs_moderation_screening_authority_config_is_digest_bound_and_fail_closed() {
    let mut table = base_table();
    let native_signer_bindings =
        native_signer_bindings_toml("moderation", [0x50, 0x51, 0x52, 0x53]);
    let sorafs: Table = toml::from_str(&format!(
        r#"
[storage]
enabled = true
moderation_screening_enabled = true
moderation_screening_authority_bundle_path = "/etc/iroha/sorafs-screening-authority.to"
moderation_screening_authority_bundle_digest_hex = "{}"
moderation_quarantine_key_provider_handle = "kms://moderation/quarantine/primary"
moderation_quarantine_key_provider_revision = 7
moderation_quarantine_key_provider_policy_digest_hex = "{}"

{native_signer_bindings}
"#,
        "11".repeat(32),
        "51".repeat(32)
    ))
    .expect("parse moderation screening authority config");
    table.insert("sorafs".into(), Value::Table(sorafs));
    let storage = load_root(table).torii.sorafs_storage;
    assert!(storage.moderation_screening_enabled);
    assert_eq!(
        storage.moderation_screening_authority_bundle_path,
        Some(PathBuf::from("/etc/iroha/sorafs-screening-authority.to"))
    );
    assert_eq!(
        storage.moderation_screening_authority_bundle_digest,
        Some([0x11; 32])
    );
    assert_eq!(
        storage
            .moderation_quarantine_key_provider
            .as_ref()
            .map(|binding| binding.handle.as_str()),
        Some("kms://moderation/quarantine/primary")
    );
    assert_eq!(
        storage
            .moderation_quarantine_key_provider
            .as_ref()
            .map(|binding| binding.revision),
        Some(7)
    );
    assert_eq!(
        storage
            .moderation_quarantine_key_provider
            .as_ref()
            .map(|binding| binding.policy_digest),
        Some([0x51; 32])
    );

    for invalid_storage in [
            r"
[storage]
enabled = true
moderation_screening_enabled = true
"
            .to_owned(),
            format!(
                r#"
[storage]
enabled = true
moderation_screening_enabled = true
moderation_screening_authority_bundle_path = "/etc/iroha/sorafs-screening-authority.to"
moderation_screening_authority_bundle_digest_hex = "{}"
"#,
                "00".repeat(32)
            ),
            format!(
                r#"
[storage]
enabled = false
moderation_screening_enabled = true
moderation_screening_authority_bundle_path = "/etc/iroha/sorafs-screening-authority.to"
moderation_screening_authority_bundle_digest_hex = "{}"
"#,
                "11".repeat(32)
            ),
            format!(
                r#"
[storage]
enabled = true
moderation_screening_enabled = true
moderation_screening_authority_bundle_path = "relative/sorafs-screening-authority.to"
moderation_screening_authority_bundle_digest_hex = "{}"
"#,
                "11".repeat(32)
            ),
            format!(
                r#"
[storage]
enabled = true
moderation_screening_enabled = true
moderation_screening_authority_bundle_path = "/etc/iroha/sorafs-screening-authority.to"
moderation_screening_authority_bundle_digest_hex = "{}"
moderation_quarantine_key_provider_handle = "kms://moderation/quarantine/test"
moderation_quarantine_key_provider_revision = 0
moderation_quarantine_key_provider_policy_digest_hex = "{}"
"#,
                "11".repeat(32),
                "AA".repeat(32)
            ),
            include_str!("../../../tests/fixtures/user_parameters/sorafs_moderation_screening_authority_config_is_digest_bound_and_fail_closed_01.conf")
            .to_owned(),
        ] {
            let mut table = base_table();
            let sorafs: Table =
                toml::from_str(&invalid_storage).expect("parse invalid screening config fixture");
            table.insert("sorafs".into(), Value::Table(sorafs));
            assert_root_rejected(table, "invalid screening authority config must fail closed");
        }
}

#[test]
fn sorafs_storage_pdp_policy_parses_governed_bounds() {
    let mut table = base_table();
    let sorafs: Table = toml::from_str(
        r"
[storage]
pdp_sample_window = 37
pdp_tree_memory_limit_bytes = 8388608

[storage.pdp_provider]
max_pending_records = 31
max_terminal_records = 47
checkpoint_max_bytes = 33554432
challenge_max_bytes = 262144
proof_max_bytes = 8388608
min_response_window_secs = 120
max_response_window_secs = 480
max_future_skew_secs = 3
terminal_retention_secs = 7200
",
    )
    .expect("parse SoraFS PDP policy");
    table.insert("sorafs".into(), Value::Table(sorafs));

    let actual = load_root(table);
    let storage = actual.torii.sorafs_storage;
    assert_eq!(storage.pdp_sample_window, 37);
    assert_eq!(storage.pdp_tree_memory_limit_bytes.0, 8_388_608);
    assert_eq!(storage.pdp_provider.max_pending_records, 31);
    assert_eq!(storage.pdp_provider.max_terminal_records, 47);
    assert_eq!(storage.pdp_provider.checkpoint_max_bytes.0, 33_554_432);
    assert_eq!(storage.pdp_provider.challenge_max_bytes.0, 262_144);
    assert_eq!(storage.pdp_provider.proof_max_bytes.0, 8_388_608);
    assert_eq!(storage.pdp_provider.min_response_window_secs, 120);
    assert_eq!(storage.pdp_provider.max_response_window_secs, 480);
    assert_eq!(storage.pdp_provider.max_future_skew_secs, 3);
    assert_eq!(storage.pdp_provider.terminal_retention_secs, 7_200);
}

#[test]
fn sorafs_storage_pdp_policy_rejects_zero_and_over_protocol_window() {
    for (sample_window, memory_limit, expected) in [
        (0, 8_388_608, "pdp_sample_window must be within"),
        (501, 8_388_608, "pdp_sample_window must be within"),
        (
            37,
            0,
            "pdp_tree_memory_limit_bytes must be greater than zero",
        ),
    ] {
        let mut table = base_table();
        let sorafs: Table = toml::from_str(&format!(
                "[storage]\npdp_sample_window = {sample_window}\npdp_tree_memory_limit_bytes = {memory_limit}\n"
            ))
            .expect("parse invalid SoraFS PDP policy fixture");
        table.insert("sorafs".into(), Value::Table(sorafs));

        let error = load_user_root(table)
            .parse()
            .expect_err("invalid PDP policy must fail config parsing");
        let report = format!("{error:?}");
        assert!(report.contains(expected), "{report}");
    }
}

#[test]
fn sorafs_storage_pdp_provider_policy_rejects_adversarial_bounds() {
    for (policy, expected) in [
        (
            "max_pending_records = 0",
            "record limits must be greater than zero",
        ),
        (
            "challenge_max_bytes = 524289",
            "challenge_max_bytes must be within",
        ),
        (
            "proof_max_bytes = 16777217",
            "proof_max_bytes must be within",
        ),
        (
            "checkpoint_max_bytes = 1024",
            "checkpoint_max_bytes must fit one maximum challenge and proof",
        ),
        (
            "min_response_window_secs = 601\nmax_response_window_secs = 600",
            "response and terminal-retention windows are inconsistent",
        ),
        (
            "max_response_window_secs = 90000",
            "response and terminal-retention windows are inconsistent",
        ),
    ] {
        let mut table = base_table();
        let sorafs: Table = toml::from_str(&format!("[storage.pdp_provider]\n{policy}\n"))
            .expect("parse invalid SoraFS PDP provider policy fixture");
        table.insert("sorafs".into(), Value::Table(sorafs));

        let error = load_user_root(table)
            .parse()
            .expect_err("invalid PDP provider policy must fail config parsing");
        let report = format!("{error:?}");
        assert!(report.contains(expected), "{report}");
    }
}

#[test]
fn sorafs_storage_privacy_aggregate_policy_parses_canonical_query() {
    let mut table = base_table();
    let native_signer_bindings = native_signer_bindings_toml("privacy", [0x60, 0x61, 0x62, 0x63]);
    let sorafs: Table = toml::from_str(&format!(
            r#"
[storage]
enabled = true
governance_dag_dir = "/var/lib/iroha/sorafs/governance"
governance_dag_publisher_peer_id = "sorafs-governance-primary"
governance_dag_signer_handle = "pkcs11:governance:privacy-primary"
governance_dag_signer_revision = 17
governance_dag_signer_policy_digest_hex = "7171717171717171717171717171717171717171717171717171717171717171"
governance_dag_publisher_public_key_hex = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"

[storage.governance_dag_service]
enabled = false
checkpoint_store_handle = "sealed://governance-dag/privacy-checkpoint-primary"
checkpoint_store_revision = 31
checkpoint_store_policy_digest_hex = "8181818181818181818181818181818181818181818181818181818181818181"

{native_signer_bindings}

[storage.privacy_aggregates]
enabled = true
cycle_seconds = 60
first_cycle_start_unix = 120
publish_delay_seconds = 17
aggregate_id_prefix = "sfm4c-governed"
query_id_hex = "b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0"
privacy_mode = "differential_privacy_with_suppression"
epsilon_numerator = 4
epsilon_denominator = 5
per_subject_metric_cap = 2
suppression_threshold = 3
policy_digest_hex = "c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0"
cycle_prf_provider_handle = "threshold-prf:transparency:primary"
cycle_prf_provider_revision = 7
cycle_prf_provider_policy_digest_hex = "d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1"
release_anchor_provider_handle = "governance-dag:transparency:primary"
release_anchor_provider_revision = 9
release_anchor_provider_policy_digest_hex = "e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1"
leader_lease_provider_handle = "sealed-cas:transparency:leader-primary"
leader_lease_provider_revision = 11
leader_lease_provider_policy_digest_hex = "f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1"
fenced_privacy_publisher_handle = "governance-cas:transparency:privacy-primary"
fenced_privacy_publisher_revision = 13
fenced_privacy_publisher_policy_digest_hex = "9191919191919191919191919191919191919191919191919191919191919191"
composition_budget_epsilon_numerator = 12
composition_budget_epsilon_denominator = 1
composition_budget_max_publications = 52

[[storage.privacy_aggregates.population_inventory]]
label = "jurisdiction-a"
digest_hex = "a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0"

[[storage.privacy_aggregates.metric_schema]]
key = "moderation_actions"
unit = "count"
"#
        ))
        .expect("parse sorafs privacy aggregate policy");
    table.insert("sorafs".into(), Value::Table(sorafs));

    let actual = load_root(table);
    let storage = actual.torii.sorafs_storage;
    assert!(storage.enabled);
    assert_eq!(
        storage.governance_dag_dir.as_deref(),
        Some(Path::new("/var/lib/iroha/sorafs/governance"))
    );
    assert_eq!(
        storage.governance_dag_publisher_peer_id.as_deref(),
        Some("sorafs-governance-primary")
    );
    assert_eq!(
        storage.governance_dag_signer_handle.as_deref(),
        Some("pkcs11:governance:privacy-primary")
    );
    assert_eq!(storage.governance_dag_signer_revision, Some(17));
    assert_eq!(
        storage.governance_dag_signer_policy_digest,
        Some([0x71; 32])
    );
    assert_eq!(
        storage.governance_dag_publisher_public_key_hex.as_deref(),
        Some("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")
    );
    let schedule = storage.privacy_aggregates;
    assert!(schedule.enabled);
    assert_eq!(schedule.cycle_seconds, 60);
    assert_eq!(schedule.first_cycle_start_unix, 120);
    assert_eq!(schedule.publish_delay_seconds, 17);
    assert_eq!(schedule.aggregate_id_prefix, "sfm4c-governed");
    assert_eq!(schedule.query_id, Some([0xB0; 32]));
    assert_eq!(schedule.population_inventory.len(), 1);
    assert_eq!(schedule.population_inventory[0].label, "jurisdiction-a");
    assert_eq!(schedule.population_inventory[0].digest, [0xA0; 32]);
    assert_eq!(schedule.metric_schema.len(), 1);
    assert_eq!(schedule.metric_schema[0].key, "moderation_actions");
    assert_eq!(schedule.metric_schema[0].unit, "count");
    assert_eq!(
        schedule.privacy_mode,
        "differential_privacy_with_suppression"
    );
    assert_eq!(schedule.epsilon_numerator, 4);
    assert_eq!(schedule.epsilon_denominator, 5);
    assert_eq!(schedule.per_subject_metric_cap, 2);
    assert_eq!(schedule.suppression_threshold, 3);
    assert_eq!(schedule.policy_digest, Some([0xC0; 32]));
    assert_eq!(
        schedule.cycle_prf_provider,
        Some(actual::SorafsTransparencyRuntimeProviderBinding {
            handle: "threshold-prf:transparency:primary".to_owned(),
            revision: 7,
            policy_digest: [0xD1; 32],
        })
    );
    assert_eq!(
        schedule.release_anchor_provider,
        Some(actual::SorafsTransparencyRuntimeProviderBinding {
            handle: "governance-dag:transparency:primary".to_owned(),
            revision: 9,
            policy_digest: [0xE1; 32],
        })
    );
    assert_eq!(
        schedule.leader_lease_provider,
        Some(actual::SorafsTransparencyRuntimeProviderBinding {
            handle: "sealed-cas:transparency:leader-primary".to_owned(),
            revision: 11,
            policy_digest: [0xF1; 32],
        })
    );
    assert_eq!(
        schedule.fenced_privacy_publisher,
        Some(actual::SorafsTransparencyRuntimeProviderBinding {
            handle: "governance-cas:transparency:privacy-primary".to_owned(),
            revision: 13,
            policy_digest: [0x91; 32],
        })
    );
    assert_eq!(schedule.composition_budget_epsilon_numerator, 12);
    assert_eq!(schedule.composition_budget_epsilon_denominator, 1);
    assert_eq!(schedule.composition_budget_max_publications, 52);
}

#[test]
fn sorafs_storage_enabled_privacy_rejects_missing_governance_dag_dir() {
    let mut table = base_table();
    let sorafs: Table = toml::from_str(
        r"
[storage]
enabled = true

[storage.privacy_aggregates]
enabled = true
",
    )
    .expect("parse missing privacy Governance DAG fixture");
    table.insert("sorafs".into(), Value::Table(sorafs));

    let error = load_user_root(table)
        .parse()
        .expect_err("enabled privacy must reject a missing Governance DAG directory");
    let report = format!("{error:?}");
    assert!(
        report.contains(
            "sorafs.storage.privacy_aggregates.enabled requires an explicit governance_dag_dir"
        ),
        "{report}"
    );
}

#[test]
fn sorafs_storage_enabled_privacy_rejects_partial_governance_signer_binding() {
    let mut table = base_table();
    let sorafs: Table = toml::from_str(
            include_str!("../../../tests/fixtures/user_parameters/sorafs_storage_enabled_privacy_rejects_partial_governance_signer_binding_01.conf"),
        )
        .expect("parse partial privacy Governance DAG fixture");
    table.insert("sorafs".into(), Value::Table(sorafs));

    let error = load_user_root(table)
        .parse()
        .expect_err("enabled privacy must reject a partial Governance DAG signer binding");
    let report = format!("{error:?}");
    assert!(
            report.contains(
                "sorafs.storage.privacy_aggregates.enabled requires the complete signed Governance DAG publisher binding"
            ),
            "{report}"
        );
}

#[test]
fn sorafs_storage_privacy_aggregate_policy_rejects_unsafe_config() {
    for (policy, expected) in [
        (
            "enabled = true",
            "policy_digest_hex is required when enabled",
        ),
        ("cycle_seconds = 0", "cycle_seconds must be positive"),
        (
            "epsilon_numerator = 2\nepsilon_denominator = 4",
            "epsilon must be a reduced positive rational",
        ),
        (
            "composition_budget_max_publications = 4097",
            "composition budget is invalid",
        ),
        (
            "policy_digest_hex = \"C0C0C0C0C0C0C0C0C0C0C0C0C0C0C0C0C0C0C0C0C0C0C0C0C0C0C0C0C0C0C0C0\"",
            "must be 64 lowercase hex characters",
        ),
    ] {
        let mut table = base_table();
        let sorafs: Table = toml::from_str(&format!("[storage.privacy_aggregates]\n{policy}\n"))
            .expect("parse invalid SoraFS privacy policy fixture");
        table.insert("sorafs".into(), Value::Table(sorafs));

        let error = load_user_root(table)
            .parse()
            .expect_err("invalid privacy aggregate policy must fail config parsing");
        let report = format!("{error:?}");
        assert!(report.contains(expected), "{report}");
    }
}

#[test]
fn sorafs_storage_privacy_runtime_provider_bindings_fail_closed() {
    let cases = [
        (
            true,
            "differential_privacy",
            include_str!(
                "../../../tests/fixtures/user_parameters/sorafs_storage_privacy_runtime_provider_bindings_fail_closed_01.conf"
            ),
            "cycle_prf_provider handle, revision, and policy digest are required together",
        ),
        (
            true,
            "differential_privacy",
            include_str!(
                "../../../tests/fixtures/user_parameters/sorafs_storage_privacy_runtime_provider_bindings_fail_closed_02.conf"
            ),
            "cycle_prf_provider_handle must be a canonical non-test production handle",
        ),
        (
            true,
            "differential_privacy",
            include_str!(
                "../../../tests/fixtures/user_parameters/sorafs_storage_privacy_runtime_provider_bindings_fail_closed_03.conf"
            ),
            "cycle_prf_provider_revision must be nonzero",
        ),
        (
            true,
            "differential_privacy",
            include_str!(
                "../../../tests/fixtures/user_parameters/sorafs_storage_privacy_runtime_provider_bindings_fail_closed_04.conf"
            ),
            "cycle_prf_provider_policy_digest_hex must be 64 lowercase hex characters",
        ),
        (
            true,
            "suppression",
            include_str!(
                "../../../tests/fixtures/user_parameters/sorafs_storage_privacy_runtime_provider_bindings_fail_closed_05.conf"
            ),
            "cycle_prf_provider binding fields must be absent when the provider is not required",
        ),
        (
            false,
            "differential_privacy",
            include_str!(
                "../../../tests/fixtures/user_parameters/sorafs_storage_privacy_runtime_provider_bindings_fail_closed_06.conf"
            ),
            "release_anchor_provider binding fields must be absent when the provider is not required",
        ),
        (
            true,
            "suppression",
            include_str!(
                "../../../tests/fixtures/user_parameters/sorafs_storage_privacy_runtime_provider_bindings_fail_closed_07.conf"
            ),
            "fenced_privacy_publisher handle, revision, and policy digest are required together",
        ),
        (
            true,
            "suppression",
            include_str!(
                "../../../tests/fixtures/user_parameters/sorafs_storage_privacy_runtime_provider_bindings_fail_closed_08.conf"
            ),
            "fenced_privacy_publisher_handle must be a canonical non-test production handle",
        ),
        (
            false,
            "suppression",
            include_str!(
                "../../../tests/fixtures/user_parameters/sorafs_storage_privacy_runtime_provider_bindings_fail_closed_09.conf"
            ),
            "fenced_privacy_publisher binding fields must be absent when the provider is not required",
        ),
    ];

    for (enabled, privacy_mode, bindings, expected) in cases {
        let mut table = base_table();
        let sorafs: Table = toml::from_str(&format!(
            r#"
[storage.privacy_aggregates]
enabled = {enabled}
cycle_seconds = 60
first_cycle_start_unix = 120
query_id_hex = "b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0"
privacy_mode = "{privacy_mode}"
policy_digest_hex = "c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0"
{bindings}

[[storage.privacy_aggregates.population_inventory]]
label = "jurisdiction-a"
digest_hex = "a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0"

[[storage.privacy_aggregates.metric_schema]]
key = "moderation_actions"
unit = "count"
"#
        ))
        .expect("parse invalid transparency provider binding fixture");
        table.insert("sorafs".into(), Value::Table(sorafs));

        let error = load_user_root(table)
            .parse()
            .expect_err("invalid transparency provider binding must fail config parsing");
        let report = format!("{error:?}");
        assert!(report.contains(expected), "{report}");
    }
}

#[test]
fn sorafs_storage_evidence_viewer_audit_schedule_parses_and_clamps_cycle() {
    let actual = load_root(table_with(
        r"
[sorafs.storage.evidence_viewer_audits]
enabled = true
cycle_seconds = 0
publish_delay_seconds = 17
",
    ));
    let schedule = actual.torii.sorafs_storage.evidence_viewer_audits;
    assert!(schedule.enabled);
    assert_eq!(schedule.cycle_seconds, 1);
    assert_eq!(schedule.publish_delay_seconds, 17);
}

#[test]
fn network_parse_clamps_zero_periods() {
    let actual = load_root(table_with(include_str!(
        "../../../tests/fixtures/user_parameters/network_parse_clamps_zero_periods_01.conf"
    )));
    let min = StdDuration::from_millis(100);
    assert_eq!(
        [
            actual.block_sync.gossip_period,
            actual.block_sync.gossip_max_period,
            actual.transaction_gossiper.gossip_period,
            actual
                .transaction_gossiper
                .dataspace
                .public_target_reshuffle,
            actual
                .transaction_gossiper
                .dataspace
                .restricted_target_reshuffle,
            actual.network.peer_gossip_period,
            actual.network.peer_gossip_max_period,
            actual.network.idle_timeout,
            actual.network.reply_writer_flush_timeout,
        ],
        [min; 9],
        "every zero network period must clamp to the shared minimum"
    );
}

#[test]
fn network_reply_writer_flush_timeout_defaults_and_parses() {
    assert_eq!(
        load_root(base_table()).network.reply_writer_flush_timeout,
        defaults::network::REPLY_WRITER_FLUSH_TIMEOUT
    );
    assert_eq!(
        load_root(table_with(
            "[network]\nreply_writer_flush_timeout_ms = 1234"
        ))
        .network
        .reply_writer_flush_timeout,
        StdDuration::from_millis(1_234)
    );
    assert_eq!(
        load_root(table_with(&format!(
            "[network]\nreply_writer_flush_timeout_ms = {}",
            i64::MAX
        )))
        .network
        .reply_writer_flush_timeout,
        StdDuration::from_millis(u64::try_from(i64::MAX).expect("positive i64 maximum fits u64"),),
        "the largest TOML integer timeout must not overflow deadline construction"
    );
}

#[test]
fn network_defaults_apply_transaction_gossip_target_caps() {
    let actual = load_root(base_table());
    assert_eq!(
        actual.transaction_gossiper.dataspace.public_target_cap,
        defaults::network::TX_GOSSIP_PUBLIC_TARGET_CAP
    );
    assert_eq!(
        actual.transaction_gossiper.dataspace.restricted_target_cap,
        defaults::network::TX_GOSSIP_RESTRICTED_TARGET_CAP
    );
}

#[test]
fn sumeragi_v2_exact_output_geometry_accepts_network_source_boundary() {
    let actual = load_root(table_with("[network]\nmax_total_connections = 131"));
    assert_eq!(
        actual
            .network
            .max_total_connections
            .map(std::num::NonZeroUsize::get),
        Some(131),
    );
}

#[test]
fn sumeragi_v2_exact_output_geometry_accepts_equal_capacity_boundary() {
    let actual = load_root(table_with(
        "[network]\nmax_total_connections = 132\n[sumeragi.queues]\nbodies = 132",
    ));
    let shared_capacity = actual::sumeragi_v2_exact_output_shared_ownership_capacity(
        (actual.sumeragi.queues.commands.get()
            / defaults::sumeragi::V2_RUNTIME_COMPLETION_RESERVE_DIVISOR)
            .max(1),
        actual.sumeragi.queues.bodies.get(),
    )
    .expect("fixture capacity must be representable");
    let source_capacity = actual
        .network
        .max_total_connections
        .expect("fixture configures the source bound")
        .get();
    assert_eq!(
        shared_capacity,
        source_capacity * defaults::sumeragi::V2_EXACT_OUTPUT_CLASS_COUNT,
    );
}

#[test]
fn sumeragi_v2_exact_output_geometry_rejects_unreservable_network_sources() {
    let error = actual::Root::from_toml_source(TomlSource::inline(table_with(
        "[network]\nmax_total_connections = 132\n[sumeragi.queues]\nbodies = 130",
    )))
    .expect_err("one maximum reply-source fanout must fit exact output");
    let report = format!("{error:?}");
    assert!(
            report.contains(
                "Sumeragi v2 outbound shared ownership capacity 394 is below one maximum fanout 396; configured network reply-source capacity is 132"
            ),
            "{report}",
        );
}

#[test]
fn sumeragi_authenticated_non_validator_sources_must_fit_network_geometry() {
    let error = actual::Root::from_toml_source(TomlSource::inline(table_with(
        "[network]\nmax_total_connections = 1",
    )))
    .expect_err("two independent authenticated sources cannot fit one connection");
    let report = format!("{error:?}");
    assert!(
            report.contains(
                "sumeragi.queues.authenticated_non_validator_sources (2) exceeds configured network authenticated-source capacity 1"
            ),
            "{report}",
        );
}

#[test]
fn sumeragi_authenticated_non_validator_sources_use_effective_lane_profile_geometry() {
    let error = actual::Root::from_toml_source(TomlSource::inline(table_with(
            include_str!("../../../tests/fixtures/user_parameters/sumeragi_authenticated_non_validator_sources_use_effective_lane_profile_geometry_01.conf"),
        )))
        .expect_err("home profile admits at most 32 independent authenticated sources");
    let report = format!("{error:?}");
    assert!(
            report.contains(
                "sumeragi.queues.authenticated_non_validator_sources (33) exceeds configured network authenticated-source capacity 32"
            ),
            "{report}",
        );
}

#[test]
fn network_defaults_apply_transaction_gossip_resend_ticks() {
    let actual = load_root(base_table());
    assert_eq!(
        actual.transaction_gossiper.gossip_resend_ticks,
        defaults::network::TRANSACTION_GOSSIP_RESEND_TICKS
    );
}

#[test]
fn network_accepts_canonical_transaction_gossip_size_boundary() {
    let actual = load_root(table_with(&format!(
        "[network]\ntransaction_gossip_size = {}",
        defaults::network::TRANSACTION_GOSSIP_MAX_SIZE
    )));

    assert_eq!(
        actual.transaction_gossiper.gossip_size,
        defaults::network::TRANSACTION_GOSSIP_MAX_SIZE
    );
}

#[test]
#[should_panic(
    expected = "network.transaction_gossip_size must not exceed the canonical per-message maximum"
)]
fn network_rejects_transaction_gossip_size_above_canonical_limit() {
    let _ = load_root(table_with(&format!(
        "[network]\ntransaction_gossip_size = {}",
        defaults::network::TRANSACTION_GOSSIP_MAX_SIZE.get() + 1
    )));
}

#[test]
fn network_deferred_send_byte_caps_default_and_clamp_zero() {
    let actual = load_root(base_table());
    assert_eq!(
        actual.network.deferred_send_max_bytes_per_peer,
        defaults::network::DEFERRED_SEND_MAX_BYTES_PER_PEER
    );
    assert_eq!(
        actual.network.deferred_send_max_bytes_total,
        defaults::network::DEFERRED_SEND_MAX_BYTES_TOTAL
    );

    let actual = load_root(table_with(
        "[network]\ndeferred_send_max_bytes_per_peer = 0\ndeferred_send_max_bytes_total = 0",
    ));
    assert_eq!(actual.network.deferred_send_max_bytes_per_peer, 1);
    assert_eq!(actual.network.deferred_send_max_bytes_total, 1);
}

include!("kura_and_snapshot_tests.rs");

#[test]
fn retired_peer_genesis_bootstrap_config_is_rejected() {
    for field in [
        "bootstrap_allowlist",
        "bootstrap_max_bytes",
        "bootstrap_response_throttle",
        "bootstrap_request_timeout",
        "bootstrap_retry_interval",
        "bootstrap_max_attempts",
        "bootstrap_enabled",
    ] {
        assert_overlay_rejected(
            &format!("[genesis]\n{field} = true"),
            &format!("retired genesis.{field} must not be accepted"),
        );
    }
}

#[test]
fn storage_legacy_budget_name_is_rejected() {
    assert_overlay_rejected(
        "[nexus.storage]\nmax_disk_usage_bytes = 1000",
        "the pre-release max_disk_usage_bytes alias must not be silently accepted",
    );
}

#[test]
fn storage_local_budget_bytes_applies_after_parse() {
    let actual = load_root(table_with(include_str!(
        "../../../tests/fixtures/user_parameters/storage_local_budget_bytes_applies_after_parse_01.conf"
    )));
    assert_eq!(
        actual.nexus.storage.local_budget_bytes.map(Bytes::get),
        Some(1_024)
    );
    assert_eq!(
        actual
            .nexus
            .storage
            .effective_local_budget_bytes
            .map(Bytes::get),
        Some(1_024)
    );
    assert_eq!(actual.kura.max_disk_usage_bytes.get(), 309);
    assert_eq!(actual.tiered_state.hot_retained_bytes.get(), 128);
}

#[test]
fn storage_budget_requests_runtime_derivation_when_left_unset() {
    let actual = load_root(base_table());
    assert!(actual.nexus.storage.local_budget_bytes.is_none());
    assert!(actual.nexus.storage.effective_local_budget_bytes.is_none());
}

#[test]
fn storage_zero_local_budget_is_rejected() {
    assert_overlay_rejected(
        "[nexus.storage]\nlocal_budget_bytes = 0",
        "zero would disable downstream enforcement and must fail parsing",
    );
}

#[test]
fn soracloud_runtime_defaults_apply() {
    let mut expected = actual::SoracloudRuntime::default();
    expected.hf.import_file_allowlist.sort();
    expected.hf.import_file_allowlist.dedup();
    assert_eq!(
        load_root(base_table()).soracloud_runtime,
        expected,
        "minimal TOML must project every Soracloud runtime default"
    );
}

#[test]
fn soracloud_runtime_inrou_bundle_archive_limits_allow_equal_file_total_and_decoded() {
    let table = table_with_soracloud_inrou_values(&[
        ("bundle_archive_max_decoded_bytes", 4_096),
        ("bundle_archive_max_file_bytes", 4_096),
        ("bundle_archive_max_total_file_bytes", 4_096),
    ]);

    let mut expected = actual::SoracloudRuntimeInrou::default();
    expected.bundle_archive_max_decoded_bytes = NonZeroU64::new(4_096).unwrap();
    expected.bundle_archive_max_file_bytes = NonZeroU64::new(4_096).unwrap();
    expected.bundle_archive_max_total_file_bytes = NonZeroU64::new(4_096).unwrap();
    assert_eq!(load_root(table).soracloud_runtime.inrou, expected);
}

#[test]
fn soracloud_runtime_inrou_bundle_archive_limits_reject_invalid_ordering() {
    for (values, description) in [
        (
            [
                ("bundle_archive_max_file_bytes", 2),
                ("bundle_archive_max_total_file_bytes", 1),
                ("bundle_archive_max_decoded_bytes", 3),
            ],
            "per-file limit above aggregate file limit",
        ),
        (
            [
                ("bundle_archive_max_file_bytes", 1),
                ("bundle_archive_max_total_file_bytes", 2),
                ("bundle_archive_max_decoded_bytes", 1),
            ],
            "aggregate file limit above decoded archive limit",
        ),
    ] {
        let table = table_with_soracloud_inrou_values(&values);
        assert_root_rejected(table, &format!("{description} must fail closed"));
    }
}

#[test]
fn soracloud_runtime_inrou_bundle_archive_limits_reject_entry_count_above_hard_ceiling() {
    let table = table_with_soracloud_inrou_values(&[(
        "bundle_archive_max_entries",
        i64::from(defaults::soracloud_runtime::INROU_BUNDLE_ARCHIVE_MAX_ENTRIES_LIMIT) + 1,
    )]);

    assert_root_rejected(
        table,
        "entry count above the hard protocol ceiling must fail closed",
    );
}

#[test]
fn soracloud_runtime_inrou_bundle_archive_byte_limits_accept_exact_hard_ceilings() {
    let values = [
        (
            "bundle_archive_max_compressed_bytes",
            defaults::soracloud_runtime::INROU_BUNDLE_ARCHIVE_MAX_COMPRESSED_BYTES_LIMIT,
        ),
        (
            "bundle_archive_max_decoded_bytes",
            defaults::soracloud_runtime::INROU_BUNDLE_ARCHIVE_MAX_DECODED_BYTES_LIMIT,
        ),
        (
            "bundle_archive_max_file_bytes",
            defaults::soracloud_runtime::INROU_BUNDLE_ARCHIVE_MAX_FILE_BYTES_LIMIT,
        ),
        (
            "bundle_archive_max_total_file_bytes",
            defaults::soracloud_runtime::INROU_BUNDLE_ARCHIVE_MAX_TOTAL_FILE_BYTES_LIMIT,
        ),
    ]
    .map(|(field, value)| {
        (
            field,
            i64::try_from(value).expect("Inrou archive hard ceiling fits i64"),
        )
    });
    let mut expected = actual::SoracloudRuntimeInrou::default();
    expected.bundle_archive_max_compressed_bytes =
        defaults::soracloud_runtime::INROU_BUNDLE_ARCHIVE_MAX_COMPRESSED_BYTES_LIMIT
            .try_into()
            .unwrap();
    expected.bundle_archive_max_decoded_bytes =
        defaults::soracloud_runtime::INROU_BUNDLE_ARCHIVE_MAX_DECODED_BYTES_LIMIT
            .try_into()
            .unwrap();
    expected.bundle_archive_max_file_bytes =
        defaults::soracloud_runtime::INROU_BUNDLE_ARCHIVE_MAX_FILE_BYTES_LIMIT
            .try_into()
            .unwrap();
    expected.bundle_archive_max_total_file_bytes =
        defaults::soracloud_runtime::INROU_BUNDLE_ARCHIVE_MAX_TOTAL_FILE_BYTES_LIMIT
            .try_into()
            .unwrap();
    assert_eq!(
        load_root(table_with_soracloud_inrou_values(&values))
            .soracloud_runtime
            .inrou,
        expected
    );
}

#[test]
fn soracloud_runtime_inrou_bundle_archive_byte_limits_reject_hard_ceiling_plus_one() {
    for (field, hard_ceiling) in [
        (
            "bundle_archive_max_compressed_bytes",
            defaults::soracloud_runtime::INROU_BUNDLE_ARCHIVE_MAX_COMPRESSED_BYTES_LIMIT,
        ),
        (
            "bundle_archive_max_decoded_bytes",
            defaults::soracloud_runtime::INROU_BUNDLE_ARCHIVE_MAX_DECODED_BYTES_LIMIT,
        ),
        (
            "bundle_archive_max_file_bytes",
            defaults::soracloud_runtime::INROU_BUNDLE_ARCHIVE_MAX_FILE_BYTES_LIMIT,
        ),
        (
            "bundle_archive_max_total_file_bytes",
            defaults::soracloud_runtime::INROU_BUNDLE_ARCHIVE_MAX_TOTAL_FILE_BYTES_LIMIT,
        ),
    ] {
        let value =
            i64::try_from(hard_ceiling + 1).expect("Inrou archive hard ceiling plus one fits i64");
        let table = table_with_soracloud_inrou_values(&[(field, value)]);
        assert_root_rejected(
            table,
            &format!("{field} above its hard ceiling must fail closed"),
        );
    }
}

#[test]
fn soracloud_runtime_hf_limits_accept_exact_hard_maxima() {
    let table = table_with_soracloud_hf_values(&[
        (
            "import_max_files",
            i64::from(defaults::soracloud_runtime::hf::IMPORT_MAX_FILES_LIMIT),
        ),
        (
            "import_max_file_bytes",
            i64::try_from(defaults::soracloud_runtime::hf::IMPORT_MAX_FILE_BYTES_LIMIT)
                .expect("hard limit fits i64"),
        ),
        (
            "import_max_total_bytes",
            i64::try_from(defaults::soracloud_runtime::hf::IMPORT_MAX_TOTAL_BYTES_LIMIT)
                .expect("hard limit fits i64"),
        ),
        (
            "model_info_max_response_bytes",
            i64::try_from(defaults::soracloud_runtime::hf::MODEL_INFO_MAX_RESPONSE_BYTES_LIMIT)
                .expect("hard limit fits i64"),
        ),
        (
            "inference_max_response_bytes",
            i64::try_from(defaults::soracloud_runtime::hf::INFERENCE_MAX_RESPONSE_BYTES_LIMIT)
                .expect("hard limit fits i64"),
        ),
    ]);

    let mut expected = actual::SoracloudRuntimeHuggingFace::default();
    expected.import_max_files = defaults::soracloud_runtime::hf::IMPORT_MAX_FILES_LIMIT;
    expected.import_max_file_bytes = defaults::soracloud_runtime::hf::IMPORT_MAX_FILE_BYTES_LIMIT;
    expected.import_max_total_bytes = defaults::soracloud_runtime::hf::IMPORT_MAX_TOTAL_BYTES_LIMIT;
    expected.model_info_max_response_bytes =
        defaults::soracloud_runtime::hf::MODEL_INFO_MAX_RESPONSE_BYTES_LIMIT;
    expected.inference_max_response_bytes =
        defaults::soracloud_runtime::hf::INFERENCE_MAX_RESPONSE_BYTES_LIMIT;
    expected.import_file_allowlist.sort();
    expected.import_file_allowlist.dedup();
    assert_eq!(load_root(table).soracloud_runtime.hf, expected);
}

#[test]
fn soracloud_runtime_hf_limits_reject_zero_and_max_plus_one() {
    let cases = [
        (
            "import_max_files",
            u64::from(defaults::soracloud_runtime::hf::IMPORT_MAX_FILES_LIMIT),
        ),
        (
            "import_max_file_bytes",
            defaults::soracloud_runtime::hf::IMPORT_MAX_FILE_BYTES_LIMIT,
        ),
        (
            "import_max_total_bytes",
            defaults::soracloud_runtime::hf::IMPORT_MAX_TOTAL_BYTES_LIMIT,
        ),
        (
            "model_info_max_response_bytes",
            defaults::soracloud_runtime::hf::MODEL_INFO_MAX_RESPONSE_BYTES_LIMIT,
        ),
        (
            "inference_max_response_bytes",
            defaults::soracloud_runtime::hf::INFERENCE_MAX_RESPONSE_BYTES_LIMIT,
        ),
    ];

    for (field, maximum) in cases {
        for value in [0, maximum + 1] {
            let table = table_with_soracloud_hf_values(&[(
                field,
                i64::try_from(value).expect("test value fits i64"),
            )]);
            assert_root_rejected(
                table,
                &format!("{field}={value} must fail outside the configured hard range"),
            );
        }
    }
}

#[test]
fn soracloud_runtime_hf_per_file_limit_must_fit_aggregate_limit() {
    let table = table_with_soracloud_hf_values(&[
        ("import_max_file_bytes", 2),
        ("import_max_total_bytes", 1),
    ]);

    assert_root_rejected(
        table,
        "per-file import limit above the aggregate limit must fail closed",
    );
}

fn production_soracloud_submission_table() -> Table {
    let key_pair = checked_onboarding_authority_ed25519_key_fixture();
    let authority = AccountId::new(key_pair.public_key().clone());
    let (_, public_key) = key_pair.public_key().to_bytes();
    let mut signer = Table::new();
    signer.insert(
        "handle".into(),
        Value::String("hsm://soracloud/runtime-primary".into()),
    );
    signer.insert("authority".into(), Value::String(authority.to_string()));
    signer.insert("algorithm".into(), Value::String("ed25519".into()));
    signer.insert(
        "public_key_hex".into(),
        Value::String(hex::encode(public_key)),
    );
    signer.insert("revision".into(), Value::Integer(7));
    signer.insert(
        "policy_digest_hex".into(),
        Value::String(hex::encode([0xA7; 32])),
    );

    let mut submission = Table::new();
    submission.insert("fee_payer".into(), Value::String("authority".into()));
    submission.insert("signer".into(), Value::Table(signer));
    submission
}

fn production_soracloud_table(proxy_only: Option<bool>, bounded_egress: bool) -> Table {
    let inrou = proxy_only.map_or(String::new(), |proxy_only| {
        format!(
            r#"
[soracloud_runtime.inrou]
enabled = true
max_concurrent_vms = 8
proxy_only = {proxy_only}
start_grace_ms = 30000
stop_grace_ms = 10000
"#
        )
    });
    let egress = bounded_egress.then_some(
            include_str!("../../../tests/fixtures/user_parameters/soracloud_runtime_hf_per_file_limit_must_fit_aggregate_limit_01.conf"),
        );
    let mut table = table_with(&format!(
        "[soracloud_runtime]\nproduction_mode = true\n{inrou}{}",
        egress.unwrap_or_default()
    ));
    table
        .get_mut("soracloud_runtime")
        .and_then(Value::as_table_mut)
        .expect("soracloud_runtime table")
        .insert(
            "submission".into(),
            Value::Table(production_soracloud_submission_table()),
        );
    table
}

#[test]
#[should_panic(expected = "egress.rate_per_minute")]
fn soracloud_runtime_production_mode_requires_fail_closed_egress_limits() {
    let _ = load_root(production_soracloud_table(Some(false), false));
}

#[test]
fn soracloud_runtime_production_mode_accepts_bounded_posture() {
    let actual = load_root(production_soracloud_table(Some(false), true));
    assert!(actual.soracloud_runtime.production_mode);
    assert_eq!(
        actual
            .soracloud_runtime
            .egress
            .rate_per_minute
            .expect("rate quota")
            .get(),
        60
    );
    assert!(!actual.soracloud_runtime.hf.allow_inference_bridge_fallback);
    let signer = actual
        .soracloud_runtime
        .submission
        .signer
        .expect("production signer binding");
    assert_eq!(signer.handle, "hsm://soracloud/runtime-primary");
    assert_eq!(signer.algorithm, Algorithm::Ed25519);
    assert_eq!(signer.revision, 7);
    assert_eq!(signer.policy_digest, [0xA7; 32]);
}

#[test]
#[should_panic(expected = "inrou.enabled")]
fn soracloud_runtime_production_mode_rejects_disabled_inrou() {
    let _ = load_root(production_soracloud_table(None, false));
}

#[test]
#[should_panic(expected = "sponsor payer requires fee_program_id")]
fn soracloud_runtime_sponsor_payer_requires_exact_program() {
    let _ = load_root(table_with(
        "[soracloud_runtime.submission]\nfee_payer = \"sponsor\"",
    ));
}

#[test]
fn soracloud_runtime_sponsor_payer_parses_exact_program_revision() {
    let sponsor = iroha_data_model::account::AccountId::new(
        checked_onboarding_authority_ed25519_key_fixture()
            .public_key()
            .clone(),
    );
    let program_id = format!("{sponsor}/runtime");
    let actual = load_root(table_with(&format!(
        r#"
[soracloud_runtime.submission]
fee_payer = "sponsor"
fee_program_id = "{program_id}"
fee_program_revision = 7
"#
    )));
    let actual::SoracloudRuntimeFeePayer::Sponsor {
        program_id: parsed,
        program_revision,
    } = actual.soracloud_runtime.submission.fee_payer
    else {
        panic!("expected exact sponsor payer");
    };
    assert_eq!(parsed.to_string(), program_id);
    assert_eq!(program_revision, 7);
}

#[test]
fn soracloud_runtime_sponsor_payer_rejects_noncanonical_program_literal() {
    let sponsor = iroha_data_model::account::AccountId::new(
        checked_onboarding_authority_ed25519_key_fixture()
            .public_key()
            .clone(),
    );
    let table = table_with(&format!(
        r#"
[soracloud_runtime.submission]
fee_payer = "sponsor"
fee_program_id = " {sponsor}/runtime"
fee_program_revision = 7
"#
    ));
    let result = std::panic::catch_unwind(|| load_root(table));
    assert!(
        result.is_err(),
        "noncanonical sponsor program literals must fail closed"
    );
}

#[test]
#[should_panic(expected = "inrou.proxy_only")]
fn soracloud_runtime_production_mode_rejects_proxy_only_inrou() {
    let _ = load_root(production_soracloud_table(Some(true), true));
}

#[test]
fn soracloud_runtime_partial_hf_overrides_keep_defaults() {
    let parsed = load_root(table_with(include_str!(
        "../../../tests/fixtures/user_parameters/soracloud_runtime_partial_hf_overrides_keep_defaults_01.conf"
    )));
    let mut expected = actual::SoracloudRuntimeHuggingFace::default();
    expected.hub_base_url = "http://127.0.0.1:52220".to_owned();
    expected.api_base_url = "http://127.0.0.1:52220/api".to_owned();
    expected.import_file_allowlist.sort();
    expected.import_file_allowlist.dedup();
    assert_eq!(parsed.soracloud_runtime.hf, expected);
}

#[test]
fn soracloud_runtime_parse_applies_explicit_overrides() {
    let parsed = load_root(table_with(
            include_str!("../../../tests/fixtures/user_parameters/soracloud_runtime_parse_applies_explicit_overrides_01.conf"),
        ))
        .soracloud_runtime;
    assert!(
        parsed
            .state_dir
            .to_string_lossy()
            .ends_with("runtime/custom"),
        "resolved path should retain configured suffix: {}",
        parsed.state_dir.display()
    );
    let mut expected = actual::SoracloudRuntime::default();
    expected.state_dir = parsed.state_dir.clone();
    expected.reconcile_interval = StdDuration::from_millis(2_500);
    expected.hydration_concurrency = NonZeroUsize::new(7).unwrap();
    expected.cache_budgets = actual::SoracloudRuntimeCacheBudgets {
        bundle_bytes: NonZeroU64::new(1_024).unwrap(),
        static_asset_bytes: NonZeroU64::new(2_048).unwrap(),
        journal_bytes: NonZeroU64::new(3_072).unwrap(),
        checkpoint_bytes: NonZeroU64::new(4_096).unwrap(),
        model_artifact_bytes: NonZeroU64::new(5_120).unwrap(),
        model_weight_bytes: NonZeroU64::new(6_144).unwrap(),
    };
    expected.inrou = actual::SoracloudRuntimeInrou {
        max_concurrent_vms: NonZeroUsize::new(5).unwrap(),
        enabled: true,
        proxy_only: true,
        bundle_archive_max_compressed_bytes: NonZeroU64::new(10_000).unwrap(),
        bundle_archive_max_decoded_bytes: NonZeroU64::new(40_000).unwrap(),
        bundle_archive_max_entries: NonZeroU32::new(123).unwrap(),
        bundle_archive_max_file_bytes: NonZeroU64::new(20_000).unwrap(),
        bundle_archive_max_total_file_bytes: NonZeroU64::new(30_000).unwrap(),
        start_grace: StdDuration::from_millis(7_500),
        stop_grace: StdDuration::from_millis(9_500),
    };
    expected.egress = actual::SoracloudRuntimeEgress {
        default_allow: true,
        allowed_hosts: vec!["api.sora.test".to_owned(), "cdn.sora.test".to_owned()],
        rate_per_minute: NonZeroU32::new(120),
        max_bytes_per_minute: NonZeroU64::new(262_144),
    };
    expected.hf = actual::SoracloudRuntimeHuggingFace {
        hub_base_url: "https://mirror.hf.test".to_owned(),
        api_base_url: "https://mirror.hf.test/api".to_owned(),
        inference_base_url: "https://router.hf.test/hf-inference/models".to_owned(),
        request_timeout: StdDuration::from_millis(21_000),
        local_execution_enabled: false,
        local_runner_program: "python3.12".to_owned(),
        local_runner_timeout: StdDuration::from_millis(45_000),
        model_host_heartbeat_ttl: StdDuration::from_millis(18_000),
        allow_inference_bridge_fallback: false,
        import_max_files: 48,
        import_max_file_bytes: 777_777,
        import_max_total_bytes: 9_999_999,
        model_info_max_response_bytes: 1_234_567,
        inference_max_response_bytes: 7_654_321,
        import_file_allowlist: vec!["*.safetensors".to_owned(), "config.json".to_owned()],
        inference_credential_provider: Some(actual::SoracloudRuntimeHfCredentialProviderBinding {
            handle: "kms://soracloud/hf-inference-primary".to_owned(),
            revision: 7,
            policy_digest: [0xA7; 32],
        }),
    };
    assert_eq!(
        parsed, expected,
        "every explicit runtime override must project"
    );
}

#[test]
fn soracloud_runtime_json_deserialize_applies_inrou_archive_defaults() {
    let parsed: SoracloudRuntime =
        norito::json::from_json(r#"{"inrou":{}}"#).expect("runtime JSON should deserialize");
    let mut emitter = Emitter::new();
    assert_eq!(
        parsed.inrou.parse(&mut emitter),
        actual::SoracloudRuntimeInrou::default()
    );
    assert!(emitter.into_result().is_ok());
}

#[test]
fn soracloud_runtime_json_deserialize_applies_explicit_overrides() {
    let json = include_str!(
        "../../../tests/fixtures/user_parameters/soracloud_runtime_json_deserialize_applies_explicit_overrides_01.conf"
    );

    let parsed: SoracloudRuntime =
        norito::json::from_json(json).expect("runtime JSON should deserialize");

    assert!(
        parsed
            .state_dir
            .value()
            .to_string_lossy()
            .ends_with("runtime/json")
    );
    assert_eq!(parsed.inrou.max_concurrent_vms.get(), 5);
    assert!(parsed.inrou.proxy_only);
    assert_eq!(
        parsed.inrou.bundle_archive_max_compressed_bytes.get(),
        10_000
    );
    assert_eq!(parsed.inrou.bundle_archive_max_decoded_bytes.get(), 40_000);
    assert_eq!(parsed.inrou.bundle_archive_max_entries.get(), 123);
    assert_eq!(parsed.inrou.bundle_archive_max_file_bytes.get(), 20_000);
    assert_eq!(
        parsed.inrou.bundle_archive_max_total_file_bytes.get(),
        30_000
    );
    assert!(parsed.egress.default_allow);
    let credential_provider = parsed
        .hf
        .inference_credential_provider
        .as_ref()
        .expect("credential-provider binding");
    assert_eq!(
        credential_provider.handle,
        "kms://soracloud/hf-inference-primary"
    );
    assert_eq!(credential_provider.revision, 7);
    assert_eq!(
        credential_provider.policy_digest_hex,
        "a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7"
    );
}

#[test]
fn soracloud_runtime_rejects_raw_hf_inference_credentials() {
    assert_overlay_rejected(
        include_str!(
            "../../../tests/fixtures/user_parameters/soracloud_runtime_rejects_raw_hf_inference_credentials_01.conf"
        ),
        "the removed raw-token field must not be accepted as a TOML alias",
    );

    let error = norito::json::from_json::<SoracloudRuntimeHuggingFace>(
        r#"{"inference_token":"must-not-enter-config"}"#,
    )
    .expect_err("the removed raw-token field must not be accepted as a JSON alias");
    assert!(error.to_string().contains("inference_token"));
}

#[test]
fn soracloud_runtime_hf_bridge_requires_exact_provider_binding() {
    let error = actual::Root::from_toml_source(TomlSource::inline(table_with(
            include_str!("../../../tests/fixtures/user_parameters/soracloud_runtime_hf_bridge_requires_exact_provider_binding_01.conf"),
        )))
        .expect_err("enabled HF bridge must require a provider binding");
    let report = format!("{error:?}");
    assert!(
        report.contains("requires inference_credential_provider"),
        "unexpected HF provider-binding error: {report}"
    );
}

#[test]
fn soracloud_runtime_parse_rejects_removed_legacy_runtime_section() {
    let removed_field = ["native", "process"].join("_");
    let error = actual::Root::from_toml_source(TomlSource::inline(table_with(&format!(
        "[soracloud_runtime.{removed_field}]"
    ))))
    .expect_err("removed legacy runtime section must not parse");
    assert!(
        !error.to_string().is_empty(),
        "removed legacy runtime section should produce a parse error"
    );
}

#[test]
fn soracloud_runtime_json_deserialize_rejects_removed_legacy_runtime_field() {
    let removed_field = ["native", "process"].join("_");
    let json = format!(r#"{{"{removed_field}":{{}}}}"#);

    let error = norito::json::from_json::<SoracloudRuntime>(&json)
        .expect_err("removed legacy runtime JSON field must be rejected");
    assert!(error.to_string().contains(&removed_field));
}

#[test]
fn nexus_hf_shared_leases_defaults_apply() {
    let policy = load_root(base_table()).nexus.hf_shared_leases;
    assert_eq!(
        (
            policy.drain_grace,
            policy.warmup_no_show_slash_bps,
            policy.assigned_heartbeat_miss_slash_bps,
            policy.assigned_heartbeat_miss_strike_threshold,
            policy.advert_contradiction_slash_bps,
        ),
        (
            StdDuration::from_millis(defaults::nexus::hf_shared_leases::DRAIN_GRACE_MS),
            defaults::nexus::hf_shared_leases::WARMUP_NO_SHOW_SLASH_BPS,
            defaults::nexus::hf_shared_leases::ASSIGNED_HEARTBEAT_MISS_SLASH_BPS,
            defaults::nexus::hf_shared_leases::ASSIGNED_HEARTBEAT_MISS_STRIKE_THRESHOLD,
            defaults::nexus::hf_shared_leases::ADVERT_CONTRADICTION_SLASH_BPS,
        ),
        "all shared-lease defaults must project in field order"
    );
}

#[test]
fn nexus_hf_shared_leases_parse_applies_explicit_overrides() {
    let actual = load_root(table_with(include_str!(
        "../../../tests/fixtures/user_parameters/nexus_hf_shared_leases_parse_applies_explicit_overrides_01.conf"
    )));
    assert_eq!(
        actual.nexus.hf_shared_leases.drain_grace,
        StdDuration::from_millis(12_345)
    );
    assert_eq!(actual.nexus.hf_shared_leases.warmup_no_show_slash_bps, 777);
    assert_eq!(
        actual
            .nexus
            .hf_shared_leases
            .assigned_heartbeat_miss_slash_bps,
        222
    );
    assert_eq!(
        actual
            .nexus
            .hf_shared_leases
            .assigned_heartbeat_miss_strike_threshold,
        4
    );
    assert_eq!(
        actual.nexus.hf_shared_leases.advert_contradiction_slash_bps,
        999
    );
}

#[test]
fn nexus_uploaded_models_defaults_apply() {
    assert_eq!(
        load_root(base_table()).nexus.uploaded_models,
        actual::NexusUploadedModels::default()
    );
}

#[test]
fn nexus_uploaded_models_parse_applies_explicit_overrides() {
    let parsed = load_root(table_with(include_str!(
        "../../../tests/fixtures/user_parameters/nexus_uploaded_models_parse_applies_explicit_overrides_01.conf"
    )));
    let mut expected = actual::NexusUploadedModels::default();
    expected.chunk_plaintext_bytes = 2_097_152;
    expected.max_active_private_sessions_per_apartment = 6;
    expected.max_session_token_budget = 4_096;
    assert_eq!(parsed.nexus.uploaded_models, expected);
}

#[test]
fn tiered_state_parse_accepts_da_store_root() {
    let mut table = base_table();
    let tiered = table
        .entry("tiered_state")
        .or_insert_with(|| Value::Table(Table::new()))
        .as_table_mut()
        .expect("tiered_state table");
    tiered.insert(
        "da_store_root".into(),
        Value::String("./storage/da_wsv_custom".to_string()),
    );

    let actual = load_root(table);
    assert_eq!(
        actual
            .tiered_state
            .da_store_root
            .as_ref()
            .expect("da_store_root must parse"),
        &PathBuf::from("./storage/da_wsv_custom")
    );
}

#[test]
fn sumeragi_v2_rejects_retired_v1_tables() {
    for retired_table in [
        "collectors",
        "advanced",
        "recovery",
        "pacing_governor",
        "rbc",
        "da",
        "debug",
        "worker",
        "vnext",
    ] {
        assert_overlay_rejected(
            &format!("[sumeragi.{retired_table}]"),
            &format!("retired sumeragi.{retired_table} must be rejected"),
        );
    }
    for retired_field in [
        "protocol_version",
        "consensus_mode",
        "block_time_ms",
        "commit_time_ms",
        "round_timeout_ms",
    ] {
        assert_overlay_rejected(
            &format!("[sumeragi]\n{retired_field} = \"retired\""),
            &format!("retired sumeragi.{retired_field} must be rejected"),
        );
    }
}

#[test]
fn root_rejects_non_bls_consensus_keys() {
    assert_overlay_rejected(
        r#"
public_key = "ed01208BA62848CF767D72E7F7F4B9D2D7BA07FEE33760F79ABE5597A51520E292A0CB"
private_key = "8026208F4C15E5D664DA3F13778801D23D4E89B76E94C1B94B389544168B6CB894F84F"
"#,
        "non-BLS consensus keys must be rejected",
    );
}

#[test]
fn root_rejects_non_bls_trusted_peer_pop_key() {
    let mut table = base_table();
    let trusted_peers_pop = table
        .get_mut("trusted_peers_pop")
        .and_then(Value::as_array_mut)
        .expect("trusted_peers_pop array");
    let first = trusted_peers_pop
        .first_mut()
        .and_then(Value::as_table_mut)
        .expect("trusted_peers_pop entry");
    first.insert(
        "public_key".into(),
        Value::String(
            "ed01208BA62848CF767D72E7F7F4B9D2D7BA07FEE33760F79ABE5597A51520E292A0CB".to_string(),
        ),
    );

    assert!(actual::Root::from_toml_source(TomlSource::inline(table)).is_err());
}

#[test]
fn sumeragi_requires_bls_allowed_algorithms() {
    assert_overlay_rejected(
        "[sumeragi.keys]\nallowed_algorithms = [\"ed25519\"]",
        "non-BLS Sumeragi key algorithms must be rejected",
    );
}

#[test]
fn retired_sumeragi_npos_config_is_rejected() {
    // NPoS policy is now governed state rather than a startup configuration
    // subtree, so stale file configuration must fail closed.
    assert_overlay_rejected(
        "[sumeragi.npos.reconfig]\nevidence_horizon_blocks = 20",
        "retired Sumeragi NPoS configuration must be rejected",
    );
}

#[test]
fn nts_parse_clamps_zero_sample_interval() {
    let mut table = base_table();
    let mut nts = Table::new();
    nts.insert("sample_interval_ms".into(), Value::Integer(0));
    table.insert("nts".into(), Value::Table(nts));
    let actual = load_root(table);
    assert_eq!(actual.nts.sample_interval, StdDuration::from_millis(100));
}

#[test]
fn telemetry_clamps_zero_telegram_metrics_period() {
    let mut table = base_table();
    let mut telemetry = Table::new();
    telemetry.insert("name".into(), Value::String("ops".to_string()));
    telemetry.insert(
        "url".into(),
        Value::String("http://localhost:8180".to_string()),
    );
    telemetry.insert(
        "telegram_metrics_url".into(),
        Value::String("http://localhost:8180/metrics".to_string()),
    );
    telemetry.insert("telegram_metrics_period_ms".into(), Value::Integer(0));
    table.insert("telemetry".into(), Value::Table(telemetry));
    let actual = load_root(table);
    let telemetry = actual.telemetry.expect("telemetry configured");
    assert_eq!(
        telemetry.telegram_metrics_period,
        Some(StdDuration::from_millis(100))
    );
}
