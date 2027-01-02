//! Compact product templates inherit the same production defaults as explicit settings.

use std::fmt::Debug;

use iroha_config::{
    base::{
        env::MockEnv,
        read::{ConfigReader, ReadConfig},
        toml::TomlSource,
    },
    parameters::user::{Banner, Crypto, DaIngest, Nexus, Nts, SorafsGc, SorafsRepair, Torii},
};
use toml::{Table, Value};

const TAIRA: &str = include_str!("../../../configs/soranexus/taira/config.toml");
const MINAMOTO: &str = include_str!("../../../configs/soranexus/nexus/config.toml");
const NEXUS_EXAMPLE: &str = include_str!("../../../defaults/nexus/config.toml");
const KAGAMI_EXAMPLE: &str = include_str!("../../../defaults/kagami/iroha3-nexus/config.toml");
const KAGAMI_TOPOLOGY: &str =
    include_str!("../../../xtask/src/kagami_profiles/nexus_topology.toml");

fn section(source: &str, path: &str) -> Table {
    let source: Value = toml::from_str(source).expect("valid checked-in template");
    path.split('.')
        .try_fold(&source, |value, key| value.get(key))
        .map_or_else(Table::new, |value| {
            value.as_table().expect("configuration section").clone()
        })
}

fn read<T: ReadConfig>(table: Table) -> T {
    ConfigReader::new()
        .with_env(MockEnv::default())
        .with_toml_source(TomlSource::inline(table))
        .read_and_complete::<T>()
        .expect("template section must load through the production schema")
}

fn merge(table: &mut Table, explicit: Table) {
    for (key, value) in explicit {
        if let (Some(Value::Table(current)), Value::Table(additions)) =
            (table.get_mut(&key), &value)
        {
            merge(current, additions.clone());
        } else {
            table.insert(key, value);
        }
    }
}

fn assert_equivalent<T: ReadConfig + Debug>(compact: Table, explicit: &str) {
    let mut expanded = compact.clone();
    merge(&mut expanded, toml::from_str(explicit).unwrap());
    // These user-level sections lack PartialEq. Comparing their complete parsed
    // values exercises ReadConfig defaults without requiring runtime secret files.
    assert_eq!(
        format!("{:?}", read::<T>(compact)),
        format!("{:?}", read::<T>(expanded))
    );
}

#[test]
fn removed_banner_and_disabled_worker_settings_keep_their_values() {
    for template in [TAIRA, MINAMOTO, NEXUS_EXAMPLE] {
        assert_equivalent::<Banner>(section(template, "ivm.banner"), "show = true\nbeep = true");
    }
    for template in [TAIRA, NEXUS_EXAMPLE] {
        assert_equivalent::<SorafsRepair>(
            section(template, "sorafs.repair"),
            "enabled = false\nclaim_ttl_secs = 900\nheartbeat_interval_secs = 60\nmax_attempts = 3\nworker_concurrency = 4",
        );
        assert_equivalent::<SorafsGc>(
            section(template, "sorafs.gc"),
            "enabled = false\ninterval_secs = 900\nmax_deletions_per_run = 500\nretention_grace_secs = 86400",
        );
    }
}

#[test]
fn taira_time_crypto_and_torii_defaults_keep_their_values() {
    assert_equivalent::<Nts>(
        section(TAIRA, "nts"),
        r"
        sample_interval_ms = 5000
        sample_cap_per_round = 8
        max_rtt_ms = 500
        trim_percent = 10
        per_peer_buffer = 16
        smoothing_enabled = false
        smoothing_alpha = 0.2
        max_adjust_ms_per_min = 50
        min_samples = 3
        max_offset_ms = 1000
        max_confidence_ms = 500
    ",
    );
    assert_equivalent::<Crypto>(
        section(TAIRA, "crypto"),
        r#"
        enable_sm_openssl_preview = false
        default_hash = "blake2b-256"
        sm2_distid_default = "1234567812345678"
    "#,
    );
    // The public template contains deployment-owned faucet/onboarding identities.
    // Parse the changed Torii budgets with its real bind address independently.
    let mut torii = section(TAIRA, "torii");
    torii.retain(|key, _| {
        [
            "address",
            "preauth_ban_capacity",
            "max_content_len",
            "query_max_inflight",
            "query_heavy_max_inflight",
            "query_queue_timeout_ms",
        ]
        .contains(&key)
    });
    let torii = read::<Torii>(torii);
    assert_eq!(torii.preauth_ban_capacity.get(), 4096);
    assert_eq!(torii.max_content_len.get(), 64_000_000);
    assert_eq!(torii.query_max_inflight.get(), 256);
    assert_eq!(torii.query_heavy_max_inflight.get(), 64);
    assert_eq!(torii.query_queue_timeout_ms.get().as_millis(), 30_000);
}

// Fee rates belong to the committed `root_fees_v1` genesis policy, not node configuration.
const NEXUS_DEFAULTS: &str = r"
    [commit]
    window_slots = 2
";

#[test]
fn compact_nexus_policy_preserves_topology_routing_and_effective_defaults() {
    for template in [
        TAIRA,
        MINAMOTO,
        NEXUS_EXAMPLE,
        KAGAMI_EXAMPLE,
        KAGAMI_TOPOLOGY,
    ] {
        let compact = section(template, "nexus");
        let mut expanded = compact.clone();
        for lane in expanded
            .get_mut("lane_catalog")
            .unwrap()
            .as_array_mut()
            .unwrap()
        {
            lane.as_table_mut()
                .unwrap()
                .insert("metadata".into(), Value::Table(Table::new()));
        }
        if [TAIRA, MINAMOTO, NEXUS_EXAMPLE].contains(&template) {
            merge(&mut expanded, toml::from_str(NEXUS_DEFAULTS).unwrap());
        }
        if template == TAIRA {
            merge(
                &mut expanded,
                toml::from_str(
                    r#"
                [fusion]
                observation_slots = 2
                [da.audit]
                interval_ms = 600000
                [da.rotation]
                max_hits_per_window = 4
                seed_tag = "iroha:da:rotate:v1\u0000"
                latency_decay = 0.25
            "#,
                )
                .unwrap(),
            );
        }
        if [MINAMOTO, NEXUS_EXAMPLE].contains(&template) {
            merge(
                &mut expanded,
                toml::from_str(
                    r#"
                [fusion]
                floor_teu = 4000
                exit_teu = 6000
                observation_slots = 2
                max_window_slots = 16
                [da]
                q_in_slot_total = 2048
                q_in_slot_per_ds_min = 8
                sample_size_base = 64
                sample_size_max = 96
                threshold_base = 43
                per_attester_shards = 25
                [da.audit]
                sample_size = 32
                window_count = 20
                interval_ms = 600000
                [da.recovery]
                request_timeout_ms = 86400000
                [da.rotation]
                max_hits_per_window = 4
                window_slots = 64
                seed_tag = "iroha:da:rotate:v1\u0000"
                latency_decay = 0.25
            "#,
                )
                .unwrap(),
            );
        }
        if template == NEXUS_EXAMPLE {
            merge(
                &mut expanded,
                toml::from_str(
                    r"
                [storage]
                budget_enforce_interval_blocks = 10
                max_wsv_memory_bytes = 8589934592
                [storage.disk_budget_weights]
                kura_blocks_bps = 3500
                wsv_snapshots_bps = 2000
                sorafs_bps = 4500
            ",
                )
                .unwrap(),
            );
        }
        assert_eq!(
            format!("{:?}", read::<Nexus>(compact)),
            format!("{:?}", read::<Nexus>(expanded))
        );
    }
    assert_eq!(
        section(KAGAMI_EXAMPLE, "nexus"),
        section(KAGAMI_TOPOLOGY, "nexus")
    );
}

#[test]
fn minamoto_inherits_complete_da_retention_policy() {
    let ingest = read::<DaIngest>(section(MINAMOTO, "torii.da_ingest"));
    let policy = ingest.replication_policy;
    let retention = |value: &iroha_config::parameters::user::DaRetentionTemplate| {
        (
            value.hot_retention_secs,
            value.cold_retention_secs,
            value.required_replicas,
            value.storage_class.clone(),
            value.governance_tag.clone(),
        )
    };
    assert_eq!(
        retention(&policy.default_retention),
        (21600, 2_592_000, 3, "warm".into(), "da.default".into())
    );
    assert_eq!(policy.overrides.len(), 3);
    for (entry, (class, hot, cold, replicas, storage, tag)) in policy.overrides.iter().zip([
        ("taikai_segment", 3600, 3600, 5, "hot", "da.taikai.live"),
        (
            "nexus_lane_sidecar",
            21600,
            604_800,
            4,
            "warm",
            "da.sidecar",
        ),
        (
            "governance_artifact",
            43200,
            15_552_000,
            3,
            "cold",
            "da.governance",
        ),
    ]) {
        assert_eq!(entry.class, class);
        assert_eq!(
            retention(&entry.retention),
            (hot, cold, replicas, storage.into(), tag.into())
        );
    }
    assert_eq!(policy.taikai_availability.len(), 3);
    for (entry, (class, hot, cold, replicas, storage, tag)) in
        policy.taikai_availability.iter().zip([
            ("hot", 3600, 3600, 5, "hot", "da.taikai.live"),
            ("warm", 21600, 21600, 4, "warm", "da.taikai.warm"),
            ("cold", 3600, 86400, 3, "cold", "da.taikai.archive"),
        ])
    {
        assert_eq!(entry.availability_class, class);
        assert_eq!(
            retention(&entry.retention),
            (hot, cold, replicas, storage.into(), tag.into())
        );
    }
}

/// The peer reference uses blank assignments for inputs supplied by the operator.
/// Single-comment values are defaults. Double comments describe optional overrides.
fn peer_reference_template(include_defaults: bool) -> Table {
    let fixture: Table = toml::from_str(include_str!("fixtures/base.toml")).unwrap();
    let mut section = "";
    let source = include_str!("../../../specs/references/peer.template.toml")
        .lines()
        .map(|line| {
            if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                section = name;
            }
            let Some(assignment) = line.strip_prefix("# ") else {
                return line.to_owned();
            };
            let Some((key, value)) = assignment.split_once('=') else {
                return line.to_owned();
            };
            let key = key.trim();
            if !key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
                return line.to_owned();
            }
            if value.is_empty() {
                if (section, key) == ("genesis", "file") {
                    return r#"file = "./genesis.signed.nrt""#.to_owned();
                }
                let table = if section.is_empty() {
                    &fixture
                } else {
                    fixture[section].as_table().unwrap()
                };
                return format!("{key} = {}", table[key]);
            }
            if include_defaults { assignment } else { line }.to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n");
    let mut template: Table = toml::from_str(&source).expect("valid peer reference TOML");
    // Bind the deployment-owned genesis anchor to the same public test identity
    // as the fixture, without requiring a local operator file.
    let genesis = template.get_mut("genesis").unwrap().as_table_mut().unwrap();
    genesis
        .remove("expected_hash_file")
        .expect("genesis anchor");
    genesis.insert(
        "expected_hash".into(),
        fixture["genesis"]["expected_hash"].clone(),
    );
    template
}

#[test]
fn peer_reference_template_matches_runtime_defaults() {
    use iroha_config::parameters::user::Root;

    let parse = |include_defaults| {
        let template = peer_reference_template(include_defaults);
        let relay = template["amx_relay"].as_table().expect("relay settings");
        for key in [
            "journal_dir",
            "poll_interval_ms",
            "max_source_heights_per_pass",
            "max_finality_proof_reads",
            "max_pending_finality_walks",
        ] {
            assert_eq!(relay.contains_key(key), include_defaults, "amx_relay.{key}");
        }
        assert!(!relay.contains_key("routes"));
        // A filename in the working directory resolves the same relative paths
        // as built-in defaults. Inline sources synthesize a test source directory.
        ConfigReader::new()
            .without_env()
            .with_toml_source(TomlSource::new("peer.toml".into(), template))
            .read_and_complete::<Root>()
            .expect("the peer reference must match the production schema")
            .parse()
            .expect("the peer reference must be valid after filling the required inputs")
    };
    let minimal = parse(false);
    let mut explicit = parse(true);
    assert!(minimal.amx_relay.routes.is_empty());
    assert!(explicit.amx_relay.routes.is_empty());

    // File and default origins differ by construction. Check these values first,
    // then use the same origin for the full redacted runtime comparison.
    assert_eq!(
        minimal.common.chain_discriminant.value(),
        explicit.common.chain_discriminant.value()
    );
    assert_eq!(
        minimal.kura.store_dir.value(),
        explicit.kura.store_dir.value()
    );
    assert_eq!(
        minimal.snapshot.store_dir.value(),
        explicit.snapshot.store_dir.value()
    );
    explicit.common.chain_discriminant = minimal.common.chain_discriminant.clone();
    explicit.kura.store_dir = minimal.kura.store_dir.clone();
    explicit.snapshot.store_dir = minimal.snapshot.store_dir.clone();
    // Sumeragi derives these siblings with the native separator. The template
    // uses forward slashes. Check both paths before aligning their Debug spelling.
    #[cfg(windows)]
    for (default, configured) in [
        (
            &minimal.sumeragi.records_dir,
            &mut explicit.sumeragi.records_dir,
        ),
        (
            &minimal.sumeragi.installation_log,
            &mut explicit.sumeragi.installation_log,
        ),
        (
            &minimal.sumeragi.sccp_outbound_dir,
            &mut explicit.sumeragi.sccp_outbound_dir,
        ),
    ] {
        assert_eq!(default.as_path(), configured.as_path());
        configured.clone_from(default);
    }
    let expected = format!("{minimal:#?}");
    let actual = format!("{explicit:#?}");
    for (index, (default, configured)) in expected.lines().zip(actual.lines()).enumerate() {
        assert_eq!(
            default,
            configured,
            "peer default differs at runtime dump line {}",
            index + 1
        );
    }
    assert_eq!(expected.lines().count(), actual.lines().count());
}

#[test]
fn queue_warnings_detect_unreachable_limits_without_changing_them() {
    use std::{num::NonZeroUsize, time::Duration};

    let mut config = read::<iroha_config::parameters::user::Root>(peer_reference_template(false))
        .parse()
        .unwrap();
    assert!(config.queue_warnings().next().is_none());

    // Exactly the global capacity, a full resend interval and explicitly
    // unthrottled sweeps all have well-defined behavior.
    config.queue.capacity_per_user = config.queue.capacity;
    config.queue.transaction_time_to_live = Duration::from_secs(3);
    config.queue.expired_cull_interval = Duration::ZERO;
    assert!(config.queue_warnings().next().is_none());

    config.queue.capacity = NonZeroUsize::MIN;
    config.queue.transaction_time_to_live -= Duration::from_nanos(1);
    config.queue.expired_cull_interval = Duration::from_micros(999);
    let warnings: Vec<_> = config.queue_warnings().collect();
    assert_eq!(warnings.len(), 3);
    for setting in [
        "capacity_per_user",
        "transaction_time_to_live_ms",
        "expired_cull_interval_ms",
    ] {
        assert!(
            warnings.iter().any(|message| message.contains(setting)),
            "{setting}"
        );
    }
    assert_eq!(
        config.queue.expired_cull_interval,
        Duration::from_micros(999)
    );
}

#[test]
fn bad_key_reports_name_the_field_and_problem_without_printing_key_text() {
    use iroha_config::parameters::user::Root;

    for (field, header) in [("public_key", "ed0120"), ("private_key", "802620")] {
        for (suffix, reason) in [
            ("CAFEBABE1", "odd number"),
            ("CAFE BABE", "whitespace"),
            ("CAFE!C0D", "non-hexadecimal"),
            ("CAFEBABE", "length"),
        ] {
            let mut template = peer_reference_template(false);
            template.insert(field.into(), format!("{header}{suffix}").into());
            let report = ConfigReader::new()
                .without_env()
                .with_toml_source(TomlSource::inline(template))
                .read_and_complete::<Root>()
                .expect_err("malformed key text");
            let rendered = format!("{report:?}");
            assert!(rendered.contains(field), "{rendered}");
            assert!(rendered.contains(reason), "{rendered}");
            assert!(!rendered.contains("CAFE"));
        }
    }
}
