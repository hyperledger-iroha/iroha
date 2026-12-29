    config_user_logical_case!(#[test] sync config_user_case_0268, "soracloud_runtime_json_deserialize_applies_inrou_archive_defaults", "user/runtime_tail_tests.rs", 285, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "91f484e03401181cddb30bca70e1c35f6f0c5b2b5b583774b57344ea89b2df21", "21f6ee9a199a97701833dcdc656c2c19baaf212b10b284f2da0bc3654dfb7799", 5 => { let parsed: SoracloudRuntime = norito::json::from_json(r#"{"inrou":{}}"#).expect("runtime JSON should deserialize"); assert_eq!( parsed.inrou.bundle_archive_max_compressed_bytes, defaults::soracloud_runtime::INROU_BUNDLE_ARCHIVE_MAX_COMPRESSED_BYTES ); assert_eq!( parsed.inrou.bundle_archive_max_decoded_bytes, defaults::soracloud_runtime::INROU_BUNDLE_ARCHIVE_MAX_DECODED_BYTES ); assert_eq!( parsed.inrou.bundle_archive_max_entries, defaults::soracloud_runtime::INROU_BUNDLE_ARCHIVE_MAX_ENTRIES ); assert_eq!( parsed.inrou.bundle_archive_max_file_bytes, defaults::soracloud_runtime::INROU_BUNDLE_ARCHIVE_MAX_FILE_BYTES ); assert_eq!( parsed.inrou.bundle_archive_max_total_file_bytes, defaults::soracloud_runtime::INROU_BUNDLE_ARCHIVE_MAX_TOTAL_FILE_BYTES ); });

    config_user_logical_case!(#[test] sync config_user_case_0269, "soracloud_runtime_json_deserialize_applies_explicit_overrides", "user/runtime_tail_tests.rs", 286, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "fc88e48108711ee6d291c8bb75e5ef62bee379fb96b57f4cf03bdf46fef8b023", "841ad65ff51421b6c88a925cb64c20d2dd108471d58f82ae59f75d2f09688e8c", 12 => { let json = r#"{
            "state_dir":"./runtime/json",
            "reconcile_interval_ms":2500,
            "hydration_concurrency":7,
            "cache_budgets":{
                "bundle_bytes":1024,
                "static_asset_bytes":2048,
                "journal_bytes":3072,
                "checkpoint_bytes":4096,
                "model_artifact_bytes":5120,
                "model_weight_bytes":6144
            },
            "inrou":{
                "max_concurrent_vms":5,
                "proxy_only":true,
                "bundle_archive_max_compressed_bytes":10000,
                "bundle_archive_max_decoded_bytes":40000,
                "bundle_archive_max_entries":123,
                "bundle_archive_max_file_bytes":20000,
                "bundle_archive_max_total_file_bytes":30000,
                "start_grace_ms":7500,
                "stop_grace_ms":9500
            },
            "egress":{
                "default_allow":true,
                "allowed_hosts":["cdn.sora.test"],
                "rate_per_minute":120,
                "max_bytes_per_minute":262144
            },
            "hf":{
                "hub_base_url":"https://mirror.hf.test",
                "api_base_url":"https://mirror.hf.test/api",
                "inference_base_url":"https://router.hf.test/hf-inference/models",
                "request_timeout_ms":21000,
                "local_execution_enabled":false,
                "local_runner_program":"python3.12",
                "local_runner_timeout_ms":45000,
                "model_host_heartbeat_ttl_ms":18000,
                "allow_inference_bridge_fallback":false,
                "import_max_files":48,
                "import_max_file_bytes":777777,
                "import_max_total_bytes":9999999,
                "import_file_allowlist":["config.json","*.safetensors"],
                "inference_credential_provider":{
                    "handle":"kms://soracloud/hf-inference-primary",
                    "revision":7,
                    "policy_digest_hex":"a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7"
                }
            }
        }"#; let parsed: SoracloudRuntime = norito::json::from_json(json).expect("runtime JSON should deserialize"); assert!( parsed .state_dir .value() .to_string_lossy() .ends_with("runtime/json") ); assert_eq!(parsed.inrou.max_concurrent_vms.get(), 5); assert!(parsed.inrou.proxy_only); assert_eq!( parsed.inrou.bundle_archive_max_compressed_bytes.get(), 10_000 ); assert_eq!(parsed.inrou.bundle_archive_max_decoded_bytes.get(), 40_000); assert_eq!(parsed.inrou.bundle_archive_max_entries.get(), 123); assert_eq!(parsed.inrou.bundle_archive_max_file_bytes.get(), 20_000); assert_eq!( parsed.inrou.bundle_archive_max_total_file_bytes.get(), 30_000 ); assert!(parsed.egress.default_allow); let credential_provider = parsed .hf .inference_credential_provider .as_ref() .expect("credential-provider binding"); assert_eq!( credential_provider.handle, "kms://soracloud/hf-inference-primary" ); assert_eq!(credential_provider.revision, 7); assert_eq!( credential_provider.policy_digest_hex, "a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7" ); });

    config_user_logical_case!(#[test] sync config_user_case_0270, "soracloud_runtime_rejects_raw_hf_inference_credentials", "user/runtime_tail_tests.rs", 287, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "ea82ee71e101258d9b3b1133f22c08160b950c45e2b8637366814ac684af132c", "a8bd2640fd805d80c2b91e7e637bdbd9b082e0739f7d9d8c6271c0ec43ddeb52", 2 => { let mut table = base_table(); let runtime = table .entry("soracloud_runtime") .or_insert_with(|| Value::Table(Table::new())) .as_table_mut() .expect("soracloud_runtime table"); let mut hf = Table::new(); hf.insert( "inference_token".into(), Value::String("must-not-enter-config".to_owned()), ); runtime.insert("hf".into(), Value::Table(hf)); assert!( actual::Root::from_toml_source(TomlSource::inline(table)).is_err(), "the removed raw-token field must not be accepted as a TOML alias" ); let error = norito::json::from_json::<SoracloudRuntimeHuggingFace>( r#"{"inference_token":"must-not-enter-config"}"#, ) .expect_err("the removed raw-token field must not be accepted as a JSON alias"); assert!(error.to_string().contains("inference_token")); });

    config_user_logical_case!(#[test] sync config_user_case_0271, "soracloud_runtime_hf_bridge_requires_exact_provider_binding", "user/runtime_tail_tests.rs", 288, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "6fea7d0f24708d84f45d9d0b6391b389bd9149adec4531d82462673050a16c49", "b2f94d871e78e26eb010f14adb65444aadda50570adf00d427e147ed4629aa84", 1 => { let mut table = base_table(); let runtime = table .entry("soracloud_runtime") .or_insert_with(|| Value::Table(Table::new())) .as_table_mut() .expect("soracloud_runtime table"); let mut hf = Table::new(); hf.insert( "allow_inference_bridge_fallback".into(), Value::Boolean(true), ); runtime.insert("hf".into(), Value::Table(hf)); let error = actual::Root::from_toml_source(TomlSource::inline(table)) .expect_err("enabled HF bridge must require a provider binding"); let report = format!("{error:?}"); assert!( report.contains("requires inference_credential_provider"), "{report}" ); });

    config_user_logical_case!(#[test] sync config_user_case_0272, "soracloud_runtime_parse_rejects_removed_legacy_runtime_section", "user/runtime_tail_tests.rs", 289, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "8fea59100a4d832fa9e1e587a08c37e29a63752532662e45f818284b8a16d71c", "84b1a67f6199231fd37c38e232b01534b8752a9e448b4c24aea8b793854ed833", 1 => { let mut table = base_table(); let runtime = table .entry("soracloud_runtime") .or_insert_with(|| Value::Table(Table::new())) .as_table_mut() .expect("soracloud_runtime table"); let removed_field = ["native", "process"].join("_"); runtime.insert(removed_field, Value::Table(Table::new())); let error = actual::Root::from_toml_source(TomlSource::inline(table)) .expect_err("removed legacy runtime section must not parse"); assert!( !error.to_string().is_empty(), "removed legacy runtime section should produce a parse error" ); });

    config_user_logical_case!(#[test] sync config_user_case_0273, "soracloud_runtime_json_deserialize_rejects_removed_legacy_runtime_field", "user/runtime_tail_tests.rs", 290, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "ff8d4205426be994131d33daf7375294211ceda6a6f944c5bdeaebb80ce33183", "661e52a46606b9fc91d350e9f889a7877d32927c2c28cacf8b7fd617d88da9c5", 1 => { let removed_field = ["native", "process"].join("_"); let json = r#"{
            "state_dir":"./runtime/json",
            "reconcile_interval_ms":2500,
            "hydration_concurrency":7,
            "cache_budgets":{
                "bundle_bytes":1024,
                "static_asset_bytes":2048,
                "journal_bytes":3072,
                "checkpoint_bytes":4096,
                "model_artifact_bytes":5120,
                "model_weight_bytes":6144
            },
            "__REMOVED_FIELD__":{},
            "inrou":{
                "max_concurrent_vms":5,
                "start_grace_ms":7500,
                "stop_grace_ms":9500
            },
            "egress":{
                "default_allow":true,
                "allowed_hosts":["cdn.sora.test"]
            },
            "hf":{
                "hub_base_url":"https://mirror.hf.test",
                "api_base_url":"https://mirror.hf.test/api",
                "inference_base_url":"https://router.hf.test/hf-inference/models",
                "request_timeout_ms":21000,
                "local_execution_enabled":false,
                "local_runner_program":"python3.12",
                "local_runner_timeout_ms":45000,
                "model_host_heartbeat_ttl_ms":18000,
                "allow_inference_bridge_fallback":false,
                "import_max_files":48,
                "import_max_file_bytes":777777,
                "import_max_total_bytes":9999999,
                "import_file_allowlist":["config.json","*.safetensors"],
                "inference_credential_provider":{
                    "handle":"kms://soracloud/hf-inference-primary",
                    "revision":7,
                    "policy_digest_hex":"a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7"
                }
            }
        }"# .replace( "\"__REMOVED_FIELD__\":{}", &format!("\"{removed_field}\":{{}}"), ); let error = norito::json::from_json::<SoracloudRuntime>(&json) .expect_err("removed legacy runtime JSON field must be rejected"); assert!(error.to_string().contains(&removed_field)); });

    config_user_logical_case!(#[test] sync config_user_case_0274, "nexus_hf_shared_leases_defaults_apply", "user/runtime_tail_tests.rs", 291, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "19edd48399e93ea2f953d15c02da741e54cf62a002e9a7b621cd5c8c7757c00f", "de0554345424dc0a8d89d9200f45ca3225107da7db36d4cbbbc4511b3dd5b21f", 5 => { let actual = load_root(base_table()); assert_eq!( actual.nexus.hf_shared_leases.drain_grace, StdDuration::from_millis(defaults::nexus::hf_shared_leases::DRAIN_GRACE_MS) ); assert_eq!( actual.nexus.hf_shared_leases.warmup_no_show_slash_bps, defaults::nexus::hf_shared_leases::WARMUP_NO_SHOW_SLASH_BPS ); assert_eq!( actual .nexus .hf_shared_leases .assigned_heartbeat_miss_slash_bps, defaults::nexus::hf_shared_leases::ASSIGNED_HEARTBEAT_MISS_SLASH_BPS ); assert_eq!( actual .nexus .hf_shared_leases .assigned_heartbeat_miss_strike_threshold, defaults::nexus::hf_shared_leases::ASSIGNED_HEARTBEAT_MISS_STRIKE_THRESHOLD ); assert_eq!( actual.nexus.hf_shared_leases.advert_contradiction_slash_bps, defaults::nexus::hf_shared_leases::ADVERT_CONTRADICTION_SLASH_BPS ); });

    config_user_logical_case!(#[test] sync config_user_case_0275, "nexus_hf_shared_leases_parse_applies_explicit_overrides", "user/runtime_tail_tests.rs", 292, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "ff2488baa2ab95fa666ed8c60f3d97fd3e28914f4b84bca80c30adb34f4bd689", "6f211e9dc5c236e209e37047bdf042531d92fc79dc944e840da3232f53becf4f", 5 => { let mut table = base_table(); let nexus = table .entry("nexus") .or_insert_with(|| Value::Table(Table::new())) .as_table_mut() .expect("nexus table"); let mut hf_shared_leases = Table::new(); hf_shared_leases.insert("drain_grace_ms".into(), Value::Integer(12_345)); hf_shared_leases.insert("warmup_no_show_slash_bps".into(), Value::Integer(777)); hf_shared_leases.insert( "assigned_heartbeat_miss_slash_bps".into(), Value::Integer(222), ); hf_shared_leases.insert( "assigned_heartbeat_miss_strike_threshold".into(), Value::Integer(4), ); hf_shared_leases.insert("advert_contradiction_slash_bps".into(), Value::Integer(999)); nexus.insert("hf_shared_leases".into(), Value::Table(hf_shared_leases)); let actual = load_root(table); assert_eq!( actual.nexus.hf_shared_leases.drain_grace, StdDuration::from_millis(12_345) ); assert_eq!(actual.nexus.hf_shared_leases.warmup_no_show_slash_bps, 777); assert_eq!( actual .nexus .hf_shared_leases .assigned_heartbeat_miss_slash_bps, 222 ); assert_eq!( actual .nexus .hf_shared_leases .assigned_heartbeat_miss_strike_threshold, 4 ); assert_eq!( actual.nexus.hf_shared_leases.advert_contradiction_slash_bps, 999 ); });

    config_user_logical_case!(#[test] sync config_user_case_0276, "nexus_uploaded_models_defaults_apply", "user/runtime_tail_tests.rs", 293, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "3371abc54ad9b8640a9cfb15d6e592c65fb4b9a4a1470398c20953b135db84e0", "12832293d05e782597d8cfe97ab09dad35a4a7281df94b1aea38159ed8cce4e0", 2 => { let actual = load_root(base_table()); assert_eq!( actual.nexus.uploaded_models.chunk_plaintext_bytes, defaults::nexus::uploaded_models::CHUNK_PLAINTEXT_BYTES ); assert_eq!( actual.nexus.uploaded_models.max_session_token_budget, defaults::nexus::uploaded_models::MAX_SESSION_TOKEN_BUDGET ); });

    config_user_logical_case!(#[test] sync config_user_case_0277, "nexus_uploaded_models_parse_applies_explicit_overrides", "user/runtime_tail_tests.rs", 294, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "298d7f6cbd827396151e609ce995a9014d87bbee781dad66edd82e0fb1b9ecdc", "43eb941c17ac183103931167477dd06d0df0d927aeb55b6aa8e5dea2af69a358", 3 => { let mut table = base_table(); let nexus = table .entry("nexus") .or_insert_with(|| Value::Table(Table::new())) .as_table_mut() .expect("nexus table"); let mut uploaded_models = Table::new(); uploaded_models.insert("chunk_plaintext_bytes".into(), Value::Integer(2_097_152)); uploaded_models.insert( "max_active_private_sessions_per_apartment".into(), Value::Integer(6), ); uploaded_models.insert("max_session_token_budget".into(), Value::Integer(4_096)); nexus.insert("uploaded_models".into(), Value::Table(uploaded_models)); let actual = load_root(table); assert_eq!( actual.nexus.uploaded_models.chunk_plaintext_bytes, 2_097_152 ); assert_eq!( actual .nexus .uploaded_models .max_active_private_sessions_per_apartment, 6 ); assert_eq!(actual.nexus.uploaded_models.max_session_token_budget, 4_096); });

    config_user_logical_case!(#[test] sync config_user_case_0278, "tiered_state_parse_accepts_da_store_root", "user/runtime_tail_tests.rs", 295, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "b21f9fea4e93ccc332d24946f28b75db297e491e22d73b5ff4bd86a6ac991261", "7d089e6238f808eb88f657a0654b6362f197d7aed8b0695fc1a0e40f43e0f61d", 1 => { let mut table = base_table(); let tiered = table .entry("tiered_state") .or_insert_with(|| Value::Table(Table::new())) .as_table_mut() .expect("tiered_state table"); tiered.insert( "da_store_root".into(), Value::String("./storage/da_wsv_custom".to_string()), ); let actual = load_root(table); assert_eq!( actual .tiered_state .da_store_root .as_ref() .expect("da_store_root must parse"), &PathBuf::from("./storage/da_wsv_custom") ); });

    config_user_logical_case!(#[test] sync config_user_case_0279, "sumeragi_v2_rejects_retired_v1_tables", "user/runtime_tail_tests.rs", 296, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "4080e5e8e8ff893aca746bce438ad66e5290b5abe1e542da6891fe73317802dc", "057d1046114d34343f8dafca9c88ea1034674e9a3062ce5c325ebce6831e79be", 2 => { for retired_table in [ "collectors", "advanced", "recovery", "pacing_governor", "rbc", "da", "debug", "worker", "vnext", ] { let mut table = base_table(); let sumeragi = table .entry("sumeragi") .or_insert_with(|| Value::Table(Table::new())) .as_table_mut() .expect("sumeragi table"); sumeragi.insert(retired_table.into(), Value::Table(Table::new())); assert!( actual::Root::from_toml_source(TomlSource::inline(table)).is_err(), "retired sumeragi.{retired_table} must be rejected", ); } for retired_field in [ "protocol_version", "consensus_mode", "block_time_ms", "commit_time_ms", "round_timeout_ms", ] { let mut table = base_table(); let sumeragi = table .entry("sumeragi") .or_insert_with(|| Value::Table(Table::new())) .as_table_mut() .expect("sumeragi table"); sumeragi.insert(retired_field.into(), Value::String("retired".to_owned())); assert!( actual::Root::from_toml_source(TomlSource::inline(table)).is_err(), "retired sumeragi.{retired_field} must be rejected", ); } });

    #[test]
    fn root_rejects_non_bls_consensus_keys() {
        let mut table = base_table();
        table.insert(
            "public_key".into(),
            Value::String(
                "ed01208BA62848CF767D72E7F7F4B9D2D7BA07FEE33760F79ABE5597A51520E292A0CB"
                    .to_string(),
            ),
        );
        table.insert(
            "private_key".into(),
            Value::String(
                "8026208F4C15E5D664DA3F13778801D23D4E89B76E94C1B94B389544168B6CB894F84F"
                    .to_string(),
            ),
        );
        assert!(actual::Root::from_toml_source(TomlSource::inline(table)).is_err());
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
                "ed01208BA62848CF767D72E7F7F4B9D2D7BA07FEE33760F79ABE5597A51520E292A0CB"
                    .to_string(),
            ),
        );

        assert!(actual::Root::from_toml_source(TomlSource::inline(table)).is_err());
    }

    config_user_logical_case!(#[test] sync config_user_case_0280, "sumeragi_requires_bls_allowed_algorithms", "user/runtime_tail_tests.rs", 299, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "34167acfe34d879e86502e04b0a5bdc2f9163d0653cfd059f092651892310abf", "129a7cc5957d612a734149497c99eb3f8f17020b2b6b99f5b68f9b5c603a07c5", 1 => { let mut table = base_table(); let sumeragi = table .entry("sumeragi") .or_insert_with(|| Value::Table(Table::new())) .as_table_mut() .expect("sumeragi table"); let keys = sumeragi .entry("keys") .or_insert_with(|| Value::Table(Table::new())) .as_table_mut() .expect("sumeragi.keys table"); keys.insert( "allowed_algorithms".into(), Value::Array(vec![Value::String("ed25519".to_string())]), ); assert!(actual::Root::from_toml_source(TomlSource::inline(table)).is_err()); });

    config_user_logical_case!(#[test] sync config_user_case_0281, "retired_sumeragi_npos_config_is_rejected", "user/runtime_tail_tests.rs", 300, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "e3089f1dba85398e843a545427e645931ff0de7394d14d3dce910f8748d024bf", "129a7cc5957d612a734149497c99eb3f8f17020b2b6b99f5b68f9b5c603a07c5", 1 => { let mut table = base_table(); let sumeragi = table .entry("sumeragi") .or_insert_with(|| Value::Table(Table::new())) .as_table_mut() .expect("sumeragi table"); let npos = sumeragi .entry("npos") .or_insert_with(|| Value::Table(Table::new())) .as_table_mut() .expect("npos table"); let reconfig = npos .entry("reconfig") .or_insert_with(|| Value::Table(Table::new())) .as_table_mut() .expect("reconfig table"); reconfig.insert("evidence_horizon_blocks".into(), Value::Integer(20)); assert!(actual::Root::from_toml_source(TomlSource::inline(table)).is_err()); });

    config_user_logical_case!(#[test] sync config_user_case_0282, "nts_parse_clamps_zero_sample_interval", "user/runtime_tail_tests.rs", 301, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "0388687569b8442684a25a5833308bb145c613808af5e3a7c941021725930804", "88e42802428383b15db8a4907efed564c02ff86407f0c10530fea0c684e51b64", 1 => { let mut table = base_table(); let mut nts = Table::new(); nts.insert("sample_interval_ms".into(), Value::Integer(0)); table.insert("nts".into(), Value::Table(nts)); let actual = load_root(table); assert_eq!(actual.nts.sample_interval, StdDuration::from_millis(100)); });

    config_user_logical_case!(#[test] sync config_user_case_0283, "telemetry_clamps_zero_telegram_metrics_period", "user/runtime_tail_tests.rs", 302, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "0d37407e21fd9705ede16c162221589b0d674fc2a73d3fc94bd988c3296e54e2", "a5c63cbbbf445834133a10c92fcb5e4ef4448335d9a18ccf19d6cb7006316b6a", 1 => { let mut table = base_table(); let mut telemetry = Table::new(); telemetry.insert("name".into(), Value::String("ops".to_string())); telemetry.insert( "url".into(), Value::String("http://localhost:8180".to_string()), ); telemetry.insert( "telegram_metrics_url".into(), Value::String("http://localhost:8180/metrics".to_string()), ); telemetry.insert("telegram_metrics_period_ms".into(), Value::Integer(0)); table.insert("telemetry".into(), Value::Table(telemetry)); let actual = load_root(table); let telemetry = actual.telemetry.expect("telemetry configured"); assert_eq!( telemetry.telegram_metrics_period, Some(StdDuration::from_millis(100)) ); });
