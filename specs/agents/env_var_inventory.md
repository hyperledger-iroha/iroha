# Environment toggle inventory

_Last refreshed via `python3 scripts/inventory_env_toggles.py --json specs/agents/env_var_inventory.json --md specs/agents/env_var_inventory.md`_

Total references: **746** · Unique variables: **199**

## ANDROID_SDK_ROOT (prod: 1)

- prod: crates/irohad/src/soracloud_runtime.rs:15797 — `if let Some(android_sdk_root) = std::env::var_os("ANDROID_SDK_ROOT") {`

## CARGO (prod: 3, test: 3)

- test: crates/iroha_test_network/src/lib.rs:2821 — `let running_under_cargo = std::env::var_os("CARGO").is_some();`
- test: crates/norito_derive/tests/ui.rs:36 — `let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());`
- test: integration_tests/src/kagami.rs:162 — `let cargo = env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());`
- prod: mochi/mochi-core/src/supervisor.rs:1308 — `let cargo = env::var_os("CARGO")`
- prod: mochi/mochi-core/src/supervisor.rs:1357 — `let cargo = env::var_os("CARGO")`
- prod: mochi/mochi-core/src/supervisor.rs:1403 — `let cargo = env::var_os("CARGO")`

## CARGO_BIN_EXE_attachment_sanitizer (test: 9)

- test: crates/iroha_torii/tests/zk_attachments_subprocess.rs:99 — `let mut cmd = Command::new(env!("CARGO_BIN_EXE_attachment_sanitizer"));`
- test: crates/iroha_torii/tests/zk_attachments_subprocess.rs:142 — `let sanitizer_path = PathBuf::from(env!("CARGO_BIN_EXE_attachment_sanitizer"));`
- test: crates/iroha_torii/tests/zk_attachments_subprocess.rs:167 — `let sanitizer_path = PathBuf::from(env!("CARGO_BIN_EXE_attachment_sanitizer"));`
- test: crates/iroha_torii/tests/zk_attachments_subprocess.rs:318 — `let sanitizer_path = PathBuf::from(env!("CARGO_BIN_EXE_attachment_sanitizer"));`
- test: crates/iroha_torii/tests/zk_attachments_subprocess.rs:343 — `let sanitizer_path = PathBuf::from(env!("CARGO_BIN_EXE_attachment_sanitizer"));`
- test: crates/iroha_torii/tests/zk_attachments_subprocess.rs:366 — `let sanitizer_path = PathBuf::from(env!("CARGO_BIN_EXE_attachment_sanitizer"));`
- test: crates/iroha_torii/tests/zk_attachments_subprocess.rs:383 — `let sanitizer_path = PathBuf::from(env!("CARGO_BIN_EXE_attachment_sanitizer"));`
- test: crates/iroha_torii/tests/zk_attachments_subprocess.rs:400 — `let sanitizer_path = PathBuf::from(env!("CARGO_BIN_EXE_attachment_sanitizer"));`
- test: crates/iroha_torii/tests/zk_attachments_subprocess.rs:418 — `let sanitizer_path = PathBuf::from(env!("CARGO_BIN_EXE_attachment_sanitizer"));`

## CARGO_BIN_EXE_iroha (test: 2)

- test: crates/iroha_cli/tests/cli_smoke.rs:72 — `env!("CARGO_BIN_EXE_iroha")`
- test: crates/iroha_cli/tests/taikai_policy.rs:22 — `env!("CARGO_BIN_EXE_iroha")`

## CARGO_BIN_EXE_iroha_monitor (test: 4)

- test: crates/iroha_monitor/tests/attach_render.rs:13 — `std::env::var_os("CARGO_BIN_EXE_iroha_monitor").map(PathBuf::from)`
- test: crates/iroha_monitor/tests/http_limits.rs:12 — `std::env::var_os("CARGO_BIN_EXE_iroha_monitor").map(PathBuf::from)`
- test: crates/iroha_monitor/tests/invalid_credentials.rs:11 — `std::env::var_os("CARGO_BIN_EXE_iroha_monitor").map(PathBuf::from)`
- test: crates/iroha_monitor/tests/smoke.rs:11 — `std::env::var_os("CARGO_BIN_EXE_iroha_monitor").map(PathBuf::from)`

## CARGO_BIN_EXE_kagami (test: 3)

- test: crates/iroha_kagami/tests/common/mod.rs:21 — `let output = Command::new(env!("CARGO_BIN_EXE_kagami"))`
- test: crates/iroha_kagami/tests/pop_embed.rs:36 — `let status = Command::new(env!("CARGO_BIN_EXE_kagami"))`
- test: integration_tests/src/kagami.rs:70 — `if let Ok(path) = env::var("CARGO_BIN_EXE_kagami") {`

## CARGO_BIN_EXE_kagami_mock (test: 1)

- test: mochi/mochi-integration/tests/supervisor.rs:37 — `let kagami = env!("CARGO_BIN_EXE_kagami_mock");`

## CARGO_BIN_EXE_koto (test: 4)

- test: crates/ivm/tests/cli_smoke.rs:6 — `let bin = env!("CARGO_BIN_EXE_koto");`
- test: crates/ivm/tests/cli_smoke.rs:59 — `let bin = env!("CARGO_BIN_EXE_koto");`
- test: crates/ivm/tests/cli_smoke.rs:96 — `let bin = env!("CARGO_BIN_EXE_koto");`
- test: crates/ivm/tests/cli_smoke.rs:135 — `let bin = env!("CARGO_BIN_EXE_koto");`

## CARGO_BIN_EXE_sorafs_chunk_dump (test: 1)

- test: crates/sorafs_chunker/tests/one_gib.rs:105 — `let chunk_dump_path = std::env::var("CARGO_BIN_EXE_sorafs_chunk_dump")`

## CARGO_BIN_NAME (prod: 3)

- prod: crates/iroha_cli/src/main_shared.rs:102 — `BuildLine::from_bin_name(env!("CARGO_BIN_NAME"))`
- prod: crates/iroha_cli/src/main_shared.rs:435 — `#[command(name = env!("CARGO_BIN_NAME"), version = env!("CARGO_PKG_VERSION"), author)]`
- prod: crates/iroha_kagami/src/genesis/generate.rs:1059 — `BuildLine::from_bin_name(env!("CARGO_BIN_NAME"))`

## CARGO_BUILD_TARGET (tool: 2)

- tool: xtask/src/poseidon_bench.rs:89 — `.unwrap_or_else(|_| std::env::var("CARGO_BUILD_TARGET").unwrap_or_default()),`
- tool: xtask/src/stage1_bench.rs:63 — `.unwrap_or_else(|_| std::env::var("CARGO_BUILD_TARGET").unwrap_or_default()),`

## CARGO_CFG_FEATURE (prod: 1)

- prod: crates/build-support/src/lib.rs:35 — `let parsed_features = env::var("CARGO_CFG_FEATURE")`

## CARGO_CFG_TARGET_ARCH (prod: 2, tool: 2)

- prod: crates/iroha_crypto/src/bin/sm_perf_check.rs:707 — `let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_else(|_| env::consts::ARCH.to_owned());`
- prod: crates/iroha_crypto/src/bin/sm_perf_check.rs:743 — `let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_else(|_| env::consts::ARCH.to_owned());`
- tool: xtask/src/poseidon_bench.rs:90 — `arch: std::env::var("CARGO_CFG_TARGET_ARCH")`
- tool: xtask/src/stage1_bench.rs:64 — `arch: std::env::var("CARGO_CFG_TARGET_ARCH")`

## CARGO_CFG_TARGET_OS (build: 4, prod: 2, tool: 2)

- build: crates/fastpq_prover/build.rs:29 — `let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();`
- build: crates/gpuzstd_cuda/build.rs:33 — `let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();`
- prod: crates/iroha_crypto/src/bin/sm_perf_check.rs:708 — `let os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_else(|_| env::consts::OS.to_owned());`
- prod: crates/iroha_crypto/src/bin/sm_perf_check.rs:744 — `let os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_else(|_| env::consts::OS.to_owned());`
- build: crates/ivm/build.rs:299 — `let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();`
- build: crates/norito/accelerators/jsonstage1_cuda/build.rs:37 — `let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();`
- tool: xtask/src/poseidon_bench.rs:92 — `os: std::env::var("CARGO_CFG_TARGET_OS")`
- tool: xtask/src/stage1_bench.rs:66 — `os: std::env::var("CARGO_CFG_TARGET_OS")`

## CARGO_FEATURE_CUDA (build: 2)

- build: crates/fastpq_prover/build.rs:27 — `let cuda_feature = env::var_os("CARGO_FEATURE_CUDA").is_some();`
- build: crates/ivm/build.rs:35 — `if env::var_os("CARGO_FEATURE_CUDA").is_some()`

## CARGO_FEATURE_CUDA_KERNEL (build: 2)

- build: crates/gpuzstd_cuda/build.rs:17 — `if env::var_os("CARGO_FEATURE_CUDA_KERNEL").is_none() {`
- build: crates/norito/accelerators/jsonstage1_cuda/build.rs:17 — `let feature_enabled = env::var_os("CARGO_FEATURE_CUDA_KERNEL").is_some();`

## CARGO_FEATURE_FASTPQ_GPU (build: 1)

- build: crates/fastpq_prover/build.rs:28 — `let fastpq_gpu_feature = env::var_os("CARGO_FEATURE_FASTPQ_GPU").is_some();`

## CARGO_FEATURE_FFI_EXPORT (prod: 1)

- prod: crates/build-support/src/lib.rs:289 — `let ffi_export = std::env::var_os("CARGO_FEATURE_FFI_EXPORT").is_some();`

## CARGO_FEATURE_FFI_IMPORT (prod: 1)

- prod: crates/build-support/src/lib.rs:288 — `let ffi_import = std::env::var_os("CARGO_FEATURE_FFI_IMPORT").is_some();`

## CARGO_FEATURE_KAGEMUSHA_CANDIDATE_SOURCE_SEAL (build: 1)

- build: crates/iroha_core/build.rs:26 — `if env::var_os("CARGO_FEATURE_KAGEMUSHA_CANDIDATE_SOURCE_SEAL").is_some() {`

## CARGO_MANIFEST_DIR (bench: 2, build: 6, example: 2, prod: 55, test: 227, tool: 6)

- prod: crates/build-support/src/lib.rs:108 — `let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").ok()?);`
- prod: crates/connect_norito_bridge/src/bin/swift_parity_regen.rs:282 — `Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/connect_norito_bridge/src/kagemusha_bridge_tests/tests/recipient_fixture_owner.rs:21 — `Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/connect_norito_bridge/src/kagemusha_bridge_tests/tests/recipient_fixture_owner.rs:28 — `let checked = Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/connect_norito_bridge/src/lib.rs:15036 — `connect_bridge_logical_case!(#[test] sync connect_bridge_case_0022, "hardware_authorization_preparation_matches_shared_mobile_vector", "lib.rs", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "871f29d53aac376ca4f6e29d18225e4cb98f0203162bd8c2bc3023539b88cd27", "c132c2bf8151e118c8f91edaa33df93d8f6ca89d20f96e9ea74e0966680117bf", 1 => { const VECTOR_PATH: &str = concat!( env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/kagemusha_request_authorization_v2_hardware.hex" ); let android = shared_request_authorization_preparation( KagemushaRequestAuthorizationPlatformV2::AndroidKeyMint, ); let ios = shared_request_authorization_preparation( KagemushaRequestAuthorizationPlatformV2::IosAppAttest, ); let actual = [ ( "authority_public_key", hex::encode(android.authority.expect_single_signatory().to_bytes().1), ), ("registration_hash", hex::encode(android.registration_hash)), ( "android_preparation", hex::encode(norito::to_bytes(&android).expect("encode Android preparation")), ), ( "android_signing_preimage", hex::encode(android.signing_bytes().expect("Android signing preimage")), ), ( "ios_preparation", hex::encode(norito::to_bytes(&ios).expect("encode iOS preparation")), ), ( "ios_client_data_hash", hex::encode(ios.signing_bytes().expect("iOS clientDataHash")), ), ]; let expected_text = std::fs::read_to_string(VECTOR_PATH).expect("read shared vector"); let expected = expected_text .lines() .filter_map(|line| { let line = line.trim(); (!line.is_empty() && !line.starts_with('#')) .then(|| line.split_once('=')) .flatten() }) .collect::<std::collections::BTreeMap<_, _>>(); let mismatches = actual .iter() .filter(|(name, value)| expected.get(name).copied() != Some(value.as_str())) .map(|(name, value)| format!("{name}={value}")) .collect::<Vec<_>>(); assert!( mismatches.is_empty(), "shared mobile hardware-authorization vector drift:\n{}", mismatches.join("\n"), ); });`
- test: crates/connect_norito_bridge/src/lib.rs:15419 — `connect_bridge_logical_case!(#[test] #[ignore = "fixture regeneration is an explicit maintainer action"] sync connect_bridge_case_0023, "regenerate_recipient_receive_offer_v2_fixtures", "lib.rs", "2c20bcb2421671d55b2648421a80c85b01bc0fababa5c1e10e76028716a3c484", "afb7e4af6b07a4b02e1687f76fad2d7605916b889b276f6fbc59d6cc0b29bc47", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let offer = realistic_recipient_receive_offer_v2(1); let fresh_amount_request = recipient_offer_fresh_amount_request_v2(&offer); let publisher_key_pair = receiver_offer_publisher_key_pair_v1(); let publisher_public_key = publisher_key_pair.public_key().to_bytes().1.to_vec(); let fixture_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")) .join("tests") .join("fixtures"); let fixtures = [ ( "offline_recipient_receive_offer_v2.hex", norito::to_bytes(&offer).expect("encode receiver offer"), ), ( "offline_recipient_payment_request_v2.hex", norito::to_bytes(&offer.request).expect("encode recipient request"), ), ( "offline_recipient_payment_request_v2_fresh_amount.hex", norito::to_bytes(&fresh_amount_request) .expect("encode fresh-amount recipient request"), ), ( "offline_recipient_registration_lineage_v2.hex", norito::to_bytes(&offer.lineage).expect("encode recipient lineage"), ), ( "offline_recipient_checkpoint_envelope.hex", offer .publisher_checkpoint_envelope .clone() .expect("receiver offer publisher envelope"), ), ( "offline_recipient_checkpoint_publisher_public_key.hex", publisher_public_key, ), ( "offline_recipient_trusted_checkpoint_v2.hex", recipient_offer_trusted_checkpoint_v2(&offer).to_vec(), ), ]; for (name, bytes) in fixtures { std::fs::write(fixture_dir.join(name), fixture_hex(&bytes)) .expect("write receiver-offer fixture"); } });`
- test: crates/connect_norito_bridge/src/sorafs_tests.rs:25 — `fs::read(format!("{}/../../{}", env!("CARGO_MANIFEST_DIR"), path))`
- prod: crates/fastpq_prover/src/poseidon_manifest.rs:10 — `env!("CARGO_MANIFEST_DIR"),`
- test: crates/fastpq_prover/tests/packing.rs:17 — `Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/fastpq_prover/tests/poseidon_manifest_consistency.rs:9 — `let metal_path = concat!(env!("CARGO_MANIFEST_DIR"), "/metal/kernels/poseidon2.metal");`
- test: crates/fastpq_prover/tests/poseidon_manifest_consistency.rs:28 — `let cuda_path = concat!(env!("CARGO_MANIFEST_DIR"), "/cuda/fastpq_cuda.cu");`
- test: crates/fastpq_prover/tests/proof_fixture.rs:23 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/fastpq_prover/tests/trace_commitment.rs:26 — `Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")`
- test: crates/fastpq_prover/tests/transcript_replay.rs:96 — `Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha/src/client.rs:24372 — `let fixture_path = client_test_expr!(value => std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")) .join("../..") .join("fixtures/sorafs_gateway/policy_override/override.json"));`
- test: crates/iroha/src/sm.rs:219 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha/tests/sm_signing.rs:36 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_cli/src/commands/sorafs.rs:13859 — `cli_sorafs_logical_case!(#[test] sync cli_sorafs_case_0026, "direct_mode_documentation_fixture_satisfies_config_schema", "sorafs.rs", 27, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "158e287cff83be1992719d8a3517d51f5549d6501282dfa7d9836f9e9d3852c7", "374ac27da99cf02a1568ad651b658ff6ef3fab47fe77b13ce023524212ba4620", 3 => { let fixture = include_str!(concat!( env!("CARGO_MANIFEST_DIR"), "/../../fixtures/documentation/sorafs_gateway_direct_mode.toml" )); let config = assert_sorafs_config_snippet_is_schema_valid(fixture); assert_eq!(config.gateway.rate_limit.window, Duration::from_secs(60)); assert_eq!( config.gateway.rate_limit.ban, Some(Duration::from_secs(10 * 60)) ); assert!(config.gateway.direct_mode.is_some()); });`
- test: crates/iroha_cli/src/compute.rs:520 — `Path::new(env!("CARGO_MANIFEST_DIR"))`
- prod: crates/iroha_cli/src/main_shared.rs:1652 — `let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));`
- prod: crates/iroha_cli/src/soracloud.rs:12720 — `Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_cli/tests/cli_smoke.rs:187 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_cli/tests/cli_smoke.rs:4641 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- prod: crates/iroha_config/src/parameters/user.rs:5049 — `let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_config/src/parameters/user.rs:29786 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_config/tests/autoscale_config.rs:10 — `let base_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/base.toml");`
- test: crates/iroha_config/tests/da_ingest_compute_limit.rs:9 — `let base_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/base.toml");`
- test: crates/iroha_config/tests/fastpq_queue_overrides.rs:21 — `std::env::set_current_dir(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_config/tests/fixtures.rs:57 — `std::env::set_current_dir(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_config/tests/fixtures.rs:626 — `let config_path = Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_config/tests/fixtures.rs:730 — `let config_path = Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_config/tests/fixtures.rs:1513 — `let config_path = Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_config/tests/pipeline_cycle_ceiling.rs:9 — `let base_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/base.toml");`
- test: crates/iroha_config/tests/pipeline_cycle_ceiling.rs:68 — `let base_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/base.toml");`
- test: crates/iroha_config/tests/sccp_route_manifest_aliases.rs:27 — `let base_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/base.toml");`
- test: crates/iroha_config/tests/sorafs_gateway_runtime_providers.rs:9 — `let base_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/base.toml");`
- test: crates/iroha_config/tests/sorafs_governance_dag_runtime_signer.rs:11 — `let base_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/base.toml");`
- test: crates/iroha_config/tests/sorafs_native_transaction_signers.rs:11 — `let base_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/base.toml");`
- test: crates/iroha_config/tests/sorafs_por_replay_archive.rs:11 — `let base_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/base.toml");`
- test: crates/iroha_config/tests/sorafs_provider_ingest_finalized_archive.rs:11 — `let base_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/base.toml");`
- test: crates/iroha_config/tests/sorafs_reputation_finalized_archive.rs:11 — `let base_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/base.toml");`
- test: crates/iroha_config/tests/sorafs_storage_pin_aliases.rs:9 — `let base_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/base.toml");`
- test: crates/iroha_config/tests/sorafs_stream_token_runtime_signer.rs:11 — `let base_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/base.toml");`
- test: crates/iroha_config/tests/sumeragi_v2_merge_runtime_config.rs:9 — `let base_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/base.toml");`
- test: crates/iroha_config/tests/transaction_ingress_limits.rs:9 — `let base_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/base.toml");`
- test: crates/iroha_config/tests/trusted_peers_pop_validation.rs:15 — `let base_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/base.toml");`
- bench: crates/iroha_core/benches/blocks/common.rs:332 — `std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../defaults/executor.to");`
- bench: crates/iroha_core/benches/validation.rs:115 — `std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../defaults/executor.to");`
- build: crates/iroha_core/build.rs:50 — `let manifest_dir = env::var("CARGO_MANIFEST_DIR")`
- build: crates/iroha_core/build.rs:149 — `let manifest_dir = env::var("CARGO_MANIFEST_DIR").ok()?;`
- example: crates/iroha_core/examples/generate_parity_fixtures.rs:28 — `let mut p = PathBuf::from(env!("CARGO_MANIFEST_DIR"));`
- prod: crates/iroha_core/src/bin/kagemusha_recursive_spend_v4_bundle.rs:1439 — `let repository_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");`
- prod: crates/iroha_core/src/bin/kagemusha_recursive_spend_v4_bundle.rs:1475 — `let repository_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");`
- prod: crates/iroha_core/src/bin/kagemusha_recursive_spend_v4_bundle.rs:2468 — `fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))?;`
- test: crates/iroha_core/src/block.rs:20363 — `let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");`
- test: crates/iroha_core/src/executor.rs:18999 — `std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../defaults/executor.to");`
- prod: crates/iroha_core/src/executor_contract_dispatch_tests.rs:279 — `std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../defaults/executor.to");`
- prod: crates/iroha_core/src/smartcontracts/isi/asset/core_numeric_mutation_tests.rs:4 — `let source_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");`
- test: crates/iroha_core/src/smartcontracts/isi/repo.rs:2464 — `env!("CARGO_MANIFEST_DIR"),`
- test: crates/iroha_core/src/smartcontracts/isi/repo.rs:2468 — `env!("CARGO_MANIFEST_DIR"),`
- test: crates/iroha_core/src/smartcontracts/isi/soracloud.rs:24400 — `let fixture_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_core/src/smartcontracts/isi/soracloud.rs:24409 — `let fixture_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_core/src/smartcontracts/isi/soracloud.rs:24418 — `let fixture_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_core/src/smartcontracts/isi/soracloud.rs:33382 — `let fixture_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))`
- prod: crates/iroha_core/src/state.rs:45265 — `Path::new(env!("CARGO_MANIFEST_DIR")).join("../iroha_config/iroha_test_config.toml");`
- test: crates/iroha_core/src/streaming.rs:3867 — `let mut dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));`
- prod: crates/iroha_core/src/tx/sandbox_state_tests.rs:70 — `let mut path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_core/tests/default_domain_independence.rs:35 — `let crates_dir = Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_core/tests/pin_registry.rs:119 — `let fixture_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(FIXTURE_PATH);`
- test: crates/iroha_core/tests/pin_registry.rs:1444 — `let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));`
- test: crates/iroha_core/tests/snapshots.rs:35 — `let mut p = PathBuf::from(env!("CARGO_MANIFEST_DIR"));`
- test: crates/iroha_core/tests/sumeragi_doc_sync.rs:71 — `Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_crypto/tests/confidential_keyset_vectors.rs:57 — `let fixture_path = Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_crypto/tests/sm2_fixture_vectors.rs:55 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_crypto/tests/sm_cli_matrix.rs:19 — `env!("CARGO_MANIFEST_DIR"),`
- prod: crates/iroha_data_model/src/bin/axt_fixtures.rs:31 — `env!("CARGO_MANIFEST_DIR"),`
- prod: crates/iroha_data_model/src/bin/axt_fixtures.rs:35 — `env!("CARGO_MANIFEST_DIR"),`
- prod: crates/iroha_data_model/src/bin/axt_fixtures.rs:39 — `env!("CARGO_MANIFEST_DIR"),`
- prod: crates/iroha_data_model/src/bin/cbsi_offline_vectors.rs:66 — `env!("CARGO_MANIFEST_DIR"),`
- prod: crates/iroha_data_model/src/bin/qr_stream_fixtures.rs:13 — `env!("CARGO_MANIFEST_DIR"),`
- prod: crates/iroha_data_model/src/bin/qr_stream_fixtures.rs:17 — `env!("CARGO_MANIFEST_DIR"),`
- prod: crates/iroha_data_model/src/bin/sumeragi_v2_wire_fixtures.rs:45 — `const FIXTURE_DIRECTORY: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/sumeragi_v2");`
- test: crates/iroha_data_model/src/identifier.rs:839 — `let fixture_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_data_model/src/isi/escrow.rs:836 — `let fixture_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))`
- prod: crates/iroha_data_model/src/lib.rs:235 — `include!(concat!(env!("CARGO_MANIFEST_DIR"), "/transparent_api.rs"));`
- prod: crates/iroha_data_model/src/lib.rs:239 — `env!("CARGO_MANIFEST_DIR"),`
- test: crates/iroha_data_model/src/nexus/manifest.rs:1020 — `let fixture_path = Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_data_model/src/nexus/manifest.rs:1152 — `let fixture_path = Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_data_model/src/nexus/manifest.rs:1161 — `let fixture_path = Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_data_model/src/qr_stream.rs:849 — `let mut path = PathBuf::from(env!("CARGO_MANIFEST_DIR"));`
- test: crates/iroha_data_model/src/soranet/vpn.rs:2776 — `PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(FIXTURE_PATH)`
- prod: crates/iroha_data_model/src/testing/axt.rs:17 — `env!("CARGO_MANIFEST_DIR"),`
- prod: crates/iroha_data_model/src/testing/axt.rs:21 — `env!("CARGO_MANIFEST_DIR"),`
- prod: crates/iroha_data_model/src/testing/axt.rs:25 — `env!("CARGO_MANIFEST_DIR"),`
- prod: crates/iroha_data_model/src/testing/cancel_asset_lock.rs:47 — `Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_data_model/src/transaction/signed_norito_rpc_fixture_tests.rs:16 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_data_model/src/transaction/signed_norito_rpc_fixture_tests.rs:25 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_data_model/tests/account_address_vectors.rs:136 — `let fixture_path = Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_data_model/tests/address_curve_registry.rs:33 — `let registry_path = Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_data_model/tests/confidential_encrypted_payload_vectors.rs:50 — `let fixture_path = Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_data_model/tests/consensus_roundtrip.rs:1356 — `Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_data_model/tests/oracle_reference_fixtures.rs:175 — `let base = Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_data_model/tests/runtime_doc_sync.rs:8 — `let repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_data_model/tests/soracloud_manifest_fixtures.rs:2015 — `let base = Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_data_model_derive/src/model.rs:624 — `let data_model_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../iroha_data_model");`
- prod: crates/iroha_genesis/src/genesis_tail_tests.rs:99 — `std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../defaults/genesis.json");`
- prod: crates/iroha_genesis/src/genesis_tail_tests.rs:114 — `std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../defaults/genesis.json");`
- test: crates/iroha_genesis/src/lib.rs:2601 — `let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(relative_path);`
- test: crates/iroha_genesis/src/lib.rs:4766 — `std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")`
- test: crates/iroha_genesis/src/lib.rs:5059 — `std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../defaults/genesis.json");`
- test: crates/iroha_i18n/src/lib.rs:496 — `let base = Path::new(env!("CARGO_MANIFEST_DIR")).join(relative);`
- test: crates/iroha_js_host/src/lib.rs:13950 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_js_host/src/lib.rs:14827 — `let manifest_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- prod: crates/iroha_kagami/samples/codec/generate.rs:13 — `let out_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("samples/codec");`
- test: crates/iroha_kagami/src/codec.rs:407 — `env!("CARGO_MANIFEST_DIR"),`
- test: crates/iroha_kagami/src/genesis/generate.rs:940 — `let repository_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");`
- test: crates/iroha_kagami/src/genesis/sign.rs:1536 — `let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");`
- test: crates/iroha_kagami/src/genesis/sign.rs:1566 — `let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");`
- test: crates/iroha_kagami/src/genesis/sign.rs:1616 — `let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");`
- test: crates/iroha_kagami/src/genesis/sign.rs:1641 — `let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");`
- test: crates/iroha_kagami/src/genesis/sign.rs:1653 — `let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");`
- test: crates/iroha_kagami/src/genesis/sign.rs:1684 — `let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");`
- test: crates/iroha_kagami/src/genesis/sign.rs:2029 — `let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");`
- test: crates/iroha_kagami/src/genesis/sign.rs:3262 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_kagami/src/genesis/sign.rs:3270 — `let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");`
- test: crates/iroha_kagami/src/genesis/sign.rs:3287 — `let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");`
- prod: crates/iroha_kagami/src/localnet.rs:616 — `env!("CARGO_MANIFEST_DIR"),`
- prod: crates/iroha_kagami/src/localnet.rs:4398 — `let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- prod: crates/iroha_kagami/src/localnet.rs:4402 — `|| PathBuf::from(env!("CARGO_MANIFEST_DIR")),`
- test: crates/iroha_kagami/src/wizard.rs:1224 — `let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");`
- test: crates/iroha_kagami/tests/codec.rs:14 — `const SAMPLE_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/samples/codec");`
- test: crates/iroha_swarm/tests/default_compose_soranet.rs:18 — `Path::new(env!("CARGO_MANIFEST_DIR")).join("../../defaults")`
- test: crates/iroha_test_network/src/bin/taira_privacy_release_runner.rs:4972 — `Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/privacy/exact12_v1.tsv");`
- test: crates/iroha_test_network/src/fslock_ports.rs:30 — `const DATA_FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/.iroha_test_network_run.json");`
- test: crates/iroha_test_network/src/fslock_ports.rs:32 — `env!("CARGO_MANIFEST_DIR"),`
- test: crates/iroha_test_network/src/lib.rs:826 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_test_samples/src/lib.rs:264 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_test_samples/src/lib.rs:301 — `let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_torii/src/da/tests/receipt_outcome_tests.rs:320 — `let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/da/ingest");`
- test: crates/iroha_torii/src/identifier_resolution.rs:658 — `let fixture_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_torii/src/soracloud.rs:12690 — `Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_torii/src/sorafs/admission.rs:603 — `Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_torii/src/sorafs/api.rs:27724 — `sorafs_api_logical_case!(#[test] sync sorafs_api_case_0122, "policy_matrix_fixture_matches_handlers", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "267ca5ea3bb4ff34393cbae96c85e30fcfe28bf85dc458c03acf6f5255a11324", "e3207a2e10c11c1ad510fd60d13a17065a9d73ffd05cae00ef0c7231aa9468fb", 2 => { let matrix_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")) .join("../..") .join("fixtures/sorafs_gateway/1.0.0/policy_matrix.json"); let bytes = fs::read(&matrix_path).expect("read policy matrix fixture"); let value: Value = norito::json::from_slice(&bytes).expect("parse policy matrix"); let array = value .as_array() .expect("policy matrix must be an array of objects"); let mut entries = HashMap::new(); for entry in array { let obj = entry .as_object() .expect("policy matrix entry must be an object"); let id = obj .get("id") .and_then(Value::as_str) .expect("policy matrix entry missing id"); let status = obj .get("status") .and_then(Value::as_u64) .and_then(|code| u16::try_from(code).ok()) .expect("policy matrix entry missing status"); let error = obj.get("error").and_then(Value::as_str).map(str::to_owned); entries.insert(id.to_string(), (status, error)); } let check_response = |id: &str, response: Response, entries: &HashMap<String, (u16, Option<String>)>| { let status = response.status().as_u16(); let body = response_json(response); let error = body.get("error").and_then(Value::as_str).map(str::to_owned); let Some((expected_status, expected_error)) = entries.get(id) else { panic!("policy matrix entry {id} missing"); }; assert_eq!(&status, expected_status, "status mismatch for {id}"); assert_eq!(&error, expected_error, "error mismatch for {id}"); }; check_response( "B2", gateway_policy_violation_response(PolicyViolation::ManifestEnvelopeMissing), &entries, ); check_response( "B5", gateway_policy_violation_response(PolicyViolation::ProviderNotAdmitted { provider_id: [0xBB; 32], }), &entries, ); check_response( "D1", gateway_compliance_denial_http_response("baseline", [0xD1; 32]), &entries, ); });`
- test: crates/iroha_torii/src/sorafs/api.rs:34835 — `std::path::Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_torii/src/tests/lib_routed_reads/routed_read_source_bounds.rs:445 — `let mut pending = vec![std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src")];`
- test: crates/iroha_torii/src/zk_attachments.rs:2229 — `let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_torii/tests/accounts_portfolio.rs:96 — `env!("CARGO_MANIFEST_DIR"),`
- test: crates/iroha_torii/tests/sorafs_discovery.rs:1391 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/iroha_zkp_halo2/src/vega/microsoft_mc/verifier_key.rs:764 — `env!("CARGO_MANIFEST_DIR"),`
- test: crates/iroha_zkp_halo2/src/vega/microsoft_mc/verifier_key.rs:768 — `env!("CARGO_MANIFEST_DIR"),`
- test: crates/iroha_zkp_halo2/src/vega/microsoft_mc/verify.rs:944 — `env!("CARGO_MANIFEST_DIR"),`
- test: crates/iroha_zkp_halo2/src/vega/microsoft_mc/verify.rs:948 — `env!("CARGO_MANIFEST_DIR"),`
- test: crates/iroha_zkp_halo2/tests/vega_engine_reachability.rs:4 — `include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/vega/engine.rs"));`
- test: crates/iroha_zkp_halo2/tests/vega_engine_reachability.rs:5 — `const FACADE_SOURCE: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/vega.rs"));`
- test: crates/iroha_zkp_halo2/tests/vega_microsoft_cross_conformance.rs:8 — `const CRATE_MANIFEST: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"));`
- test: crates/iroha_zkp_halo2/tests/vega_microsoft_cross_conformance.rs:9 — `const VEGA_FACADE: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/vega.rs"));`
- test: crates/iroha_zkp_halo2/tests/vega_microsoft_cross_conformance.rs:11 — `env!("CARGO_MANIFEST_DIR"),`
- test: crates/iroha_zkp_halo2/tests/vega_microsoft_cross_conformance.rs:15 — `env!("CARGO_MANIFEST_DIR"),`
- test: crates/iroha_zkp_halo2/tests/vega_microsoft_cross_conformance.rs:19 — `env!("CARGO_MANIFEST_DIR"),`
- test: crates/irohad/src/main.rs:567 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/irohad/src/main.rs:11627 — `irohad_main_logical_cases!(#[test] sync irohad_main_case_0074, "build_line_env_override_takes_precedence", "main.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "a396b1e7e0ddba69a62d608b8f401b0586975118c0ef25ab94bc4d861652bbc1", "d8b2398fc45bf3dc00a51534d50c9d7e6f64900e35affff5f56b4e6264afa2ad", "80abfdab833ac7455dc57cc4754812d68f13dd450fb18377b2e707d0963868b1", 3 => { assert_eq!( resolve_build_line_from_env(Some("iroha2".to_owned()), "iroha3d"), BuildLine::Iroha2 ); assert_eq!( resolve_build_line_from_env(Some("iroha3".to_owned()), "iroha3d"), BuildLine::Iroha3 ); assert_eq!( resolve_build_line_from_env(Some("unknown".to_owned()), "iroha3d"), BuildLine::Iroha3 ); }; #[test] sync irohad_main_case_0075, "operator_signatures_allowlist_adds_node_key_when_enabled", "main.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "ab7d7b4a5d4fafba5d925dea10a18da68c431c85e1619f11be38bd1cf42f36ac", "4230835f2bb3d0c234bf92fdcc619875c5c524bcbc1928a7fce60d318a221fcd", "82140944540bdeb065a7f38afb49a0660e533d14800985475a60330813abb424", 1 => { let mut config = Config::from_toml_source(TomlSource::inline(minimal_config_table())) .expect("default config"); let node_public_key = config.common.key_pair.public_key().clone(); config.torii.operator_signatures.allow_node_key = true; config.torii.operator_signatures.allowed_public_keys.clear(); ensure_operator_node_key_allowlisted(&mut config); assert!( config .torii .operator_signatures .allowed_public_keys .contains(&node_public_key), "node public key should be allow-listed when allow_node_key is enabled" ); }; #[test] sync irohad_main_case_0076, "operator_signatures_allowlist_keeps_node_key_unique", "main.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "468f559a2ea04c9401dd3d379a8fb90fb0150f09782e63d4e494d9fc911b6b18", "9065e96ad708baa39207298edfe89fc03d5d08492b2ee7bdb3f0a3fcf1bb6910", "8236a20ae1ba2e58e3ce9475b1340dcdcb1ade71f24627c71f583510e198f292", 1 => { let mut config = Config::from_toml_source(TomlSource::inline(minimal_config_table())) .expect("default config"); let node_public_key = config.common.key_pair.public_key().clone(); config.torii.operator_signatures.allow_node_key = true; config .torii .operator_signatures .allowed_public_keys .push(node_public_key.clone()); ensure_operator_node_key_allowlisted(&mut config); let count = config .torii .operator_signatures .allowed_public_keys .iter() .filter(|key| *key == &node_public_key) .count(); assert_eq!(count, 1, "node public key should not be duplicated"); }; #[test] sync irohad_main_case_0077, "operator_signatures_allowlist_respects_disabled_node_key_flag", "main.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "85cc150fec998ca3ee7407e6f63bd23c4911cf3b2a5190270e7cb2d4030b3338", "8fab7d444f645915fce355daa592acb4bddfd5ef7a2ad005293253dc28775dea", "ec22ba0e1508324c019781c92474a12a95b99771dd0a6d91751d3070bd50ed59", 1 => { let mut config = Config::from_toml_source(TomlSource::inline(minimal_config_table())) .expect("default config"); config.torii.operator_signatures.allow_node_key = false; config.torii.operator_signatures.allowed_public_keys.clear(); ensure_operator_node_key_allowlisted(&mut config); assert!( config .torii .operator_signatures .allowed_public_keys .is_empty(), "allow-list should remain unchanged when allow_node_key is disabled" ); }; #[test] sync irohad_main_case_0078, "iroha2_disarms_soranet_streaming", "main.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f0972d44f5f52c97402c3fda4f818764a9981fad7bb7c31e0b153a8b75e62271", "a678285a80a25dbf7f080376aee3e31050ebd6f41cd32c6b4b2b4d454d116eee", "1af91b2b231b8c119ef6ac5fc148c9a5409bcaced4766bc0992215f36239917e", 1 => { let mut config = Config::from_toml_source(TomlSource::inline(minimal_config_table())) .expect("default config"); config.streaming.soranet.enabled = true; enforce_build_line(BuildLine::Iroha2, &mut config).expect("should sanitize"); assert!(!config.streaming.soranet.enabled); }; #[test] sync irohad_main_case_0079, "iroha2_disarms_nexus_flag_without_multilane", "main.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "372379fda91f0525d3c43ae8057c4ea9be7a0182a57960a978fd5accd937e5b2", "540b12535d704496b3a73ff5463a9c4ca67551fd7865f3a9e464d3534561133b", "d38da1ab3bc8067450a2bf3d1f7088b6b1a203bfadf12cdb9b929cda4f5723a9", 1 => { let mut config = Config::from_toml_source(TomlSource::inline(minimal_config_table())) .expect("default config"); config.nexus.enabled = true; enforce_build_line(BuildLine::Iroha2, &mut config).expect("nexus flag should be disarmed"); assert!(!config.nexus.enabled); }; #[test] sync irohad_main_case_0080, "iroha2_disarms_sorafs_switches", "main.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "dfa760e12f8c55e313a50ac2de806b65b7557bf3523dc69df3b0174384b1966d", "fe76fb512de7fbcf5f34b54dea6ef2e3cf35ba575659608117e0ae5c5cedad39", "85db7664e6608fdc1acb12dc35c6fc2480f1b813b332b0bebc75133a694d4ea4", 2 => { let mut config = Config::from_toml_source(TomlSource::inline(minimal_config_table())) .expect("default config"); config.torii.sorafs_storage.enabled = true; config.torii.sorafs_discovery.discovery_enabled = true; enforce_build_line(BuildLine::Iroha2, &mut config).expect("should sanitize"); assert!(!config.torii.sorafs_storage.enabled); assert!(!config.torii.sorafs_discovery.discovery_enabled); }; #[test] sync irohad_main_case_0081, "iroha2_rejects_multilane_catalog", "main.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "780651d9b6b337e2995118030df7e05b0b96d47cac204fb069ba8202a8313777", "9a4e62e1fe28ad917f3eaf29647a0b44b8fadd4359a30969ea5635adb29a26a3", "c05e3a6d25e82e30811b75ec46e8a6c9ffe332c8f71578133f69d1392aad2cc3", 1 => { let mut config = Config::from_toml_source(TomlSource::inline(minimal_config_table())) .expect("default config"); let catalog = LaneCatalog::new( NonZeroU32::new(2).expect("non-zero"), vec![ LaneConfig::default(), LaneConfig { id: LaneId::new(1), dataspace_id: DataSpaceId::UNIVERSAL, alias: "governance".to_string(), description: Some("governance lane".to_string()), ..LaneConfig::default() }, ], ) .expect("catalog"); config.nexus.lane_catalog = catalog.clone(); config.nexus.lane_config = iroha_config::parameters::actual::LaneConfig::from_catalog(&catalog); let err = enforce_build_line(BuildLine::Iroha2, &mut config).expect_err("must fail"); let rendered = format!("{err:?}"); assert!(rendered.contains("Nexus")); }; #[test] sync irohad_main_case_0082, "iroha2_rejects_lane_overrides_without_nexus", "main.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "90b00d9103ab8bc8ae964c5a2abab2e3e187c2a1e760dff2820cd1e3753d1345", "73b3f0252f178fd545f3aebd2b5726a491b0e99c2d09bd957b0f5ff53389b92a", "cf126815902a6145d641a77be7337c91d236cffcac2dbe6a38d19abb66780297", 2 => { let err = Config::from_toml_source(TomlSource::inline(single_lane_override_config_table())) .expect_err("lane overrides should be rejected when nexus is disabled"); let rendered = format!("{err:?}"); assert!( rendered.contains("nexus.enabled"), "error should point at the required nexus flag: {rendered}" ); assert!( rendered.contains("single-lane"), "error should mention single-lane boundary: {rendered}" ); }; #[test] sync irohad_main_case_0083, "sora_profile_enables_nexus_and_catalog", "main.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "5ef48380a9978cd4aa2a3d8c6348506e6b081bbc5f138942302a0c14088b1a96", "320a14bf91c1fa231d319931107f702adeace39bbf179e252a1812339f1cbf39", "a589783f35d42a3a86427b23ed63f5a76731095cb9a6030b95ac70ab53b972ce", 9 => { let mut config = Config::from_toml_source(TomlSource::inline(minimal_config_table())) .expect("default config"); assert!(config.nexus.enabled); config.apply_sora_profile(); assert!(config.nexus.enabled); assert_eq!(config.nexus.lane_catalog.lane_count().get(), 3); assert_eq!(config.nexus.lane_config.entries().len(), 3); let lane_aliases: Vec<_> = config .nexus .lane_catalog .lanes() .iter() .map(|lane| lane.alias.as_str()) .collect(); assert_eq!(lane_aliases, ["core", "governance", "zk"]); assert!( config .nexus .lane_catalog .lanes() .iter() .all(|lane| lane.dataspace_id == DataSpaceId::UNIVERSAL), "the Sora profile's logical lanes must share the universal physical dataspace" ); let dataspace_aliases: Vec<_> = config .nexus .dataspace_catalog .entries() .iter() .map(|entry| entry.alias.as_str()) .collect(); assert_eq!(dataspace_aliases, ["universal"]); assert!(nexus_topology_is_custom(&config.nexus)); assert!(should_use_config_router(&config.nexus)); }; #[test] sync irohad_main_case_0084, "config_router_requires_enabled_flag", "main.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "475467ed08b7ef85cb0b50e15b3e05722543d2708822933eec70f7b73efb2d9c", "ab6ab2c9ccc63717f69c83b0fc61c6ff882a585a2267a5c7ea9bc9c30db0ced8", "7ae2491e0f90b140458462d5746ee0945327e239fe7bd06fc59f95e9952444f9", 3 => { let err = Config::from_toml_source(TomlSource::inline(multilane_config_table(false))) .expect_err("multilane config should be rejected without nexus flag"); assert!( format!("{err:?}").contains("nexus.enabled"), "missing nexus-enabled hint: {err:?}" ); let config = Config::from_toml_source(TomlSource::inline(multilane_config_table(true))) .expect("enabled multilane config"); assert!(nexus_topology_is_custom(&config.nexus)); assert!(should_use_config_router(&config.nexus)); }; #[test] sync irohad_main_case_0085, "nexus_profile_defaults_enable_flag", "main.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "61dcad837bd0ac1c8dd99f74aaf13f5136610ae6ed096e264b501fc82a6bf1ab", "c79b345b77cee568b29fc0fcf3a37a2a9ddc5594ca298da54e39ba4a6079158d", "31c15d81ebaf249391b71ec8c891662fe112aaba62eb744fac8e44d305de2b1b", 7 => { let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../defaults/nexus/config.toml"); assert!( Config::from_toml_source( TomlSource::from_file(path.clone()).expect("read nexus defaults config") ) .is_err(), "the unprovisioned profile must not be a runnable node config" ); let config = load_unprovisioned_profile_for_inspection(&path); assert!(config.nexus.enabled); assert_eq!(config.nexus.dataspace_catalog.entries().len(), 1); assert!(nexus_topology_is_custom(&config.nexus)); assert!(should_use_config_router(&config.nexus)); let lane_aliases: Vec<_> = config .nexus .lane_catalog .lanes() .iter() .map(|lane| lane.alias.as_str()) .collect(); assert_eq!(lane_aliases, ["core", "governance", "zk"]); let dataspace_aliases: Vec<_> = config .nexus .dataspace_catalog .entries() .iter() .map(|entry| entry.alias.as_str()) .collect(); assert_eq!(dataspace_aliases, ["universal"]); });`
- test: crates/irohad/src/main.rs:11631 — `let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../defaults/nexus/config.toml");`
- test: crates/irohad/src/main.rs:14406 — `irohad_main_logical_cases!(#[test] sync irohad_main_case_0093, "high_priority_relay_subscribes_to_consensus_safety", "main.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "a1e48dbe285db79041c6d0581f09b5f5c0d555cefb912d262b03c6ffa98f5b8e", "4a04fc8e4eb1a8fb6b844cb935c729f7bf5e226c1f3a33053bd2139f6ac6e4fe", "16a3857c31b5fcfe417dd338215177ca97494f2d728a19f88762deb50f1c58a4", 1 => { use iroha_p2p::network::{SubscriberFilter, message::Topic}; irohad_main_exact_check!(eq => high_priority_relay_filter(), SubscriberFilter::topics([Topic::ConsensusSafety, Topic::Consensus, Topic::Control,])); }; #[test] sync irohad_main_case_0094, "standard_launcher_does_not_derive_six_sorafs_authority_signers_from_node_key", "main.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "1d349dafa175208bac63ff659df0591fbe5f73b2125173e26de83e9967b03e79", "361476ca37a79fd882bc2c8f09aed9c129657e088b604e73311ed66265f8b018", "bfdb3b05c0296c17798ef9cda6d5f63dc1c16c386b73707eb35deb6c412d5516", 24 => { let dependencies = IrohaRuntimeDeps::default(); assert!(dependencies.sorafs_stream_token_signer.is_none()); assert!(dependencies.sorafs_proof_outcome_signer.is_none()); assert!(dependencies.sorafs_repair_transaction_signer.is_none()); assert!(dependencies.sorafs_reserve_transaction_signer.is_none()); assert!(dependencies.sorafs_orderbook_transaction_signer.is_none()); assert!(dependencies.sorafs_moderation_transaction_signer.is_none()); assert!(dependencies.sorafs_moderation_settlement_handoff.is_none()); assert!(dependencies.sorafs_moderation_publication_handoff.is_none()); assert!(dependencies.sorafs_moderation_panel_notification.is_none()); irohad_main_exact_check!(bool => dependencies .sorafs_governance_dag_ipfs_authenticator .is_none()); irohad_main_exact_check!(bool => dependencies .sorafs_governance_dag_head_authenticator .is_none()); irohad_main_exact_check!(bool => dependencies .sorafs_governance_dag_checkpoint_store .is_none()); irohad_main_exact_check!(bool => dependencies .sorafs_appeal_finance_checkpoint_runtime .is_none()); assert!(dependencies.sorafs_evidence_viewer_webauthn.is_none()); assert!(dependencies.sorafs_evidence_viewer_grants.is_none()); assert!(dependencies.sorafs_evidence_viewer_receipt_signer.is_none()); assert!(dependencies.sorafs_evidence_viewer_erasure.is_none()); irohad_main_exact_check!(bool => dependencies .sorafs_evidence_viewer_checkpoint_store .is_none()); irohad_main_exact_check!(bool => dependencies .sorafs_evidence_viewer_compaction_archive .is_none()); irohad_main_exact_check!(bool => dependencies .sorafs_moderation_panel_notification_archive .is_none()); irohad_main_exact_check!(bool => dependencies .sorafs_pop_credential_provider_registry .is_none()); irohad_main_exact_check!(bool => dependencies .sorafs_provider_ingest_checkpoint_runtime .is_none()); irohad_main_exact_check!(bool => dependencies .sorafs_provider_ingest_retention_authority .is_none()); assert!(dependencies.sorafs_reputation_retention_authority.is_none()); }; #[test] sync irohad_main_case_0095, "governance_dag_service_accepts_exact_embedded_publisher_binding", "main.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "091891969a3399a01d36dbb4e06512e4515d362a12b9ac46811fe0b152e7c4a9", "2e2675ff55b54b6e916961580264343d8fe9e50709306ee6dbfcbe2908c5bea2", "7d3f1aa65e07bc2a798c7707ff01bd66206d3afe4c0a7ec10daeda83649d123b", 5 => { let signer = Arc::new(GovernanceDagPublisherBindingSigner::from_seed(0x51)); let public_key = signer.public_key_bytes(); let storage = governance_dag_service_storage(public_key); let runtime_deps = IrohaRuntimeDeps::default().with_sorafs_governance_dag_signer(signer); validate_governance_dag_service_publisher_binding( &storage, runtime_deps.sorafs_governance_dag_signer.as_deref(), ) .expect("service, producer configuration, and runtime signer must cross-bind"); irohad_main_exact_check!(eq => storage.governance_dag_signer_handle.as_deref(), Some(GOVERNANCE_DAG_PUBLISHER_HANDLE)); assert_eq!(storage.governance_dag_signer_revision, Some(1)); irohad_main_exact_check!(eq => storage.governance_dag_signer_policy_digest, Some(GOVERNANCE_DAG_PUBLISHER_POLICY_DIGEST)); irohad_main_exact_check!(eq => storage.governance_dag_publisher_peer_id.as_deref(), Some(GOVERNANCE_DAG_PUBLISHER_PEER_ID)); assert!(storage.governance_dag_dir.is_some()); }; #[test] sync irohad_main_case_0096, "disabled_governance_dag_service_leaves_shared_checkpoint_store_for_local_producer", "main.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "5c0d7b3efbb231544748af4f98667558cc6fad6587c85701d0dae04abbe0d8a0", "4eeea74e8474edee75fbd1572f09163197b3c3c902525a280fe000094b9e29f7", "cd164b663845577a941f4d839052a772aa02e454395d8775461c2d18c6dae605", 2 => { let signer = Arc::new(GovernanceDagPublisherBindingSigner::from_seed(0x57)); let mut storage = governance_dag_service_storage(signer.public_key_bytes()); storage.governance_dag_service.enabled = false; storage.governance_dag_service.publisher_public_key_hex = None; let runtime_deps = IrohaRuntimeDeps::default() .with_sorafs_governance_dag_signer(signer) .with_sorafs_governance_dag_checkpoint_store(Arc::new( GovernanceDagCheckpointBindingStore, )); let launch = resolve_governance_dag_service_launch(&storage, &runtime_deps) .expect("disabled public service must leave producer-owned roles available"); irohad_main_exact_check!(bool => launch.is_none(), "disabled public service must not start a supervised service"); irohad_main_exact_check!(bool => runtime_deps .sorafs_governance_dag_checkpoint_store .is_some(), "the same resolved checkpoint store remains available for NodeRuntimeDeps"); }; #[test] sync irohad_main_case_0097, "governance_dag_publisher_binding_signer_produces_valid_ed25519_signatures", "main.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "9ad36749ccc55e98991972a6f798067a39810605e9a6f57d87562078f347e621", "0fec3fd5c8dc24ba0ed1c28603ecd8f2cdf5defe2c1d3aeb42271f5d40e8ee64", "3610fa331e5fa6907aa9a67cad9e9eb62479265b175eec2d099f82ffa3ac5cad", 2 => { let signer = GovernanceDagPublisherBindingSigner::from_seed(0x50); let payload = sorafs_node::governance_dag_key_transition_signing_payload_v1(1, 2, [0x50; 32]) .expect("governance key-transition payload"); let purpose = sorafs_node::GovernanceDagSigningPurposeV1::KeyTransition; let signature = sorafs_node::GovernanceDagRuntimeSigner::sign(&signer, purpose, &payload) .expect("sign payload"); let repeated = sorafs_node::GovernanceDagRuntimeSigner::sign(&signer, purpose, &payload) .expect("repeat signing"); assert_eq!(signature, repeated); irohad_main_exact_check!(eq => sorafs_node::GovernanceDagRuntimeSigner::handle(&signer), GOVERNANCE_DAG_PUBLISHER_HANDLE); iroha_crypto::Signature::from_bytes(&signature) .verify(signer.key_pair.public_key(), &payload) .expect("deterministic Governance DAG signature must verify"); }; #[test] sync irohad_main_case_0098, "governance_dag_service_rejects_substituted_publisher_configuration", "main.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "e8b42e1112df0910d26f27719f19dfa25b30793a63a22c4c4b1854e54f1c2259", "de0eb34dfbde8e4ea10186efcd47c49c07b51ed3e63a0c746eec4fdaaf0a1700", "310bfb5070723473784204421c451ef5219a7d2b5915c2006a7e7b5d93a45cbb", 1 => { let signer = GovernanceDagPublisherBindingSigner::from_seed(0x52); let producer_public_key = signer.public_key_bytes(); let mut storage = governance_dag_service_storage(producer_public_key); storage.governance_dag_service.publisher_public_key_hex = Some(hex::encode(governance_dag_publisher_public_key(0x53))); let error = validate_governance_dag_service_publisher_binding(&storage, Some(&signer)) .expect_err("substituted service publisher key must fail before state access"); irohad_main_exact_check!(bool => error .to_string() .contains("does not match the embedded producer configuration")); }; #[test] sync irohad_main_case_0099, "governance_dag_service_rejects_missing_or_substituted_runtime_signer", "main.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "56eae871e30dc30e78e16fe4047c1f7564b9ff8aa2d6673686244d16c9381dde", "25d92d64ae726e4961f3d657ced883a06fef72f952d6e6390c8e54b2637ff000", "c01d2f77e854298a00f1aaecaba713a340409d558c064a67d7681fdcc36ed9ca", 2 => { let public_key = governance_dag_publisher_public_key(0x54); let storage = governance_dag_service_storage(public_key); let missing = resolve_governance_dag_service_launch(&storage, &IrohaRuntimeDeps::default()) .expect_err("missing embedded producer signer must fail before state access"); irohad_main_exact_check!(bool => missing .to_string() .contains("requires the embedded producer runtime signer")); let substituted = GovernanceDagPublisherBindingSigner::from_seed(0x55); let error = validate_governance_dag_service_publisher_binding(&storage, Some(&substituted)) .expect_err("substituted runtime signer must fail before state access"); irohad_main_exact_check!(bool => error .to_string() .contains("does not match the embedded producer runtime signer")); }; #[test] sync irohad_main_case_0100, "governance_dag_service_rejects_missing_embedded_producer_configuration", "main.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "6c92e688b63c01161f5d1f6033ab66a67f16ff4b001e2e690b43c364d0403c72", "af265d34998b7ed0760aa9f0c78e47c0ed77c66b9bae55f95af1645de3e36855", "c0cbd6123155bb8d7b7b7d2e39f300f06ebc0ca9dd4160cb642b284fae839f34", 1 => { let signer = GovernanceDagPublisherBindingSigner::from_seed(0x56); let public_key = signer.public_key_bytes(); let mut storage = governance_dag_service_storage(public_key); storage.governance_dag_publisher_public_key_hex = None; let error = validate_governance_dag_service_publisher_binding(&storage, Some(&signer)) .expect_err("missing embedded producer binding must fail before state access"); irohad_main_exact_check!(bool => error .to_string() .contains("requires the embedded producer public-key binding")); }; #[test] sync irohad_main_case_0101, "repository_iroha3_dev_default_config_requests_no_runtime_providers", "main.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "4387866d1c38e9858658f4de63a4039bc672581da0b96445069bd27f63f9b41d", "22b5b70bf983dfcd4aec6c84daa31a0d75afacb4ae9fea53ea80773cdd61e994", "a4a6056327c0a88fc40394d80bdfe048484edc6e16326d0a5341d34848134111", 1 => { let path = Path::new(env!("CARGO_MANIFEST_DIR")) .join("../../defaults/kagami/iroha3-dev/config.toml"); let config = load_unprovisioned_profile_for_inspection(&path); let bindings = IrohaRuntimeProviderBindingsV1::try_from_config(&config) .expect("project default provider bindings"); irohad_main_exact_check!(bool => bindings.is_empty(), "stock newcomer defaults must not require a deployment registry"); }; #[test] sync irohad_main_case_0102, "reputation_runtime_provider_presence_fails_closed_in_both_modes", "main.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "dc0052842f40797005437035760e4b0ecd61c84e8b11c9c0db0a62a05ebfa939", "55e9a4fd484592cf9e2eb95490d8a43b9e7507c4234351f16a425fb2d34b5265", "57888605d3a91c23d1e15a233defd0344a1f0e1413ae19f735c81632ab0fb0bf", 4 => { assert!(validate_reputation_runtime_provider_presence(false, [false; 4]).is_ok()); for provider_presence in [ [true, false, false, false], [false, true, false, false], [false, false, true, false], [false, false, false, true], ] { irohad_main_exact_check!(eq => validate_reputation_runtime_provider_presence(false, provider_presence), Err("disabled SoraFS reputation runtime rejects unexpected runtime providers")); } irohad_main_exact_check!(bool => validate_reputation_runtime_provider_presence(true, [true; 4]).is_ok(), "enabled reputation runtime passes presence validation before exact qualification"); for (provider_presence, expected_error) in [ ( [false, true, true, true], "enabled SoraFS reputation runtime requires an injected monotonic journal-checkpoint provider", ), ( [true, false, true, true], "enabled SoraFS reputation runtime requires an injected authenticated journal-transaction submitter", ), ( [true, true, false, true], "enabled SoraFS reputation runtime requires an injected external threshold signer", ), ( [true, true, true, false], "enabled SoraFS reputation runtime requires an injected authenticated Governance DAG adapter", ), ] { irohad_main_exact_check!(eq => validate_reputation_runtime_provider_presence(true, provider_presence), Err(expected_error)); } }; #[test] sync irohad_main_case_0103, "reputation_archive_presence_matches_runtime_enablement", "main.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "2679fba47bfdcf373784a2b656b1cf29c1e5f6a2b3a5ea0568276a869e236d8c", "8182ea8973ae4df26786f8a103a55175b9a8a23b6280a78b0c172b19a5c1f6c0", "3edb85557dbed91db116871fa8961ac668c2296aea7b294bf3e3e4b0348fc4ab", 4 => { assert!(validate_reputation_archive_presence(false, false).is_ok()); assert!(validate_reputation_archive_presence(true, true).is_ok()); irohad_main_exact_check!(eq => validate_reputation_archive_presence(true, false), Err( "enabled SoraFS reputation runtime requires its daemon-owned archive before Sumeragi startup" )); irohad_main_exact_check!(eq => validate_reputation_archive_presence(false, true), Err("disabled SoraFS reputation runtime rejects an unexpected Sumeragi archive")); }; #[test] sync irohad_main_case_0104, "provider_ingest_archive_presence_matches_runtime_enablement", "main.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "7312fc3fdb2e295159de63bf8e707ae5ea60f9c5fef046ed9850ea2994d2f60a", "877e9b985cd485f901819647350bd3d26b7c5c74afbcde33ba1a8e7a5e8058c0", "791d4125870ed355447e0f7eadee93c3ff8b84439870dd272c9c0dd2669ce0e6", 4 => { assert!(validate_provider_ingest_archive_presence(false, false).is_ok()); assert!(validate_provider_ingest_archive_presence(true, true).is_ok()); irohad_main_exact_check!(eq => validate_provider_ingest_archive_presence(true, false), Err( "enabled SoraFS provider-ingest runtime requires its daemon-owned archive before Sumeragi startup" )); irohad_main_exact_check!(eq => validate_provider_ingest_archive_presence(false, true), Err("disabled SoraFS provider-ingest runtime rejects an unexpected finalized archive")); }; #[test] sync irohad_main_case_0105, "provider_attestation_journal_remains_fail_closed_until_activation_is_qualified", "main.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "9ea0834ed37adab4db4ab2bb0fe2f684c403c8b00cf434045d59c85fe8795f80", "ffe5470380e21e0f8575908ac5c56706f8bbd5877c0c1937315909da0ec2a62a", "8b0421fc05e5ca77c354b22227c370405ea44ef609f61e0bf720bfb697bb298d", 3 => { assert!(validate_provider_attestation_journal_activation(false).is_ok()); irohad_main_exact_check!(eq => validate_provider_attestation_journal_activation(true), Err( "SoraFS provider-attestation journal capture is not yet activation-qualified; the concrete finalized-archive scanner, bounded store initialization, rollback-resistant time, approval signer, and authenticated inventory must be wired before enabling it" )); let startup = include_str!("main.rs") .split_once("pub(crate) async fn start_with_runtime_deps") .expect("runtime-dependency startup entry") .1; let activation_gate = startup .find("validate_provider_attestation_journal_activation") .expect("provider-attestation activation gate"); let supervisor = startup .find("let mut supervisor = Supervisor::new()") .expect("supervisor construction"); irohad_main_exact_check!(bool => activation_gate < supervisor, "an unqualified capture request must fail before any supervised child starts"); }; #[test] sync irohad_main_case_0106, "provider_ingest_archive_is_qualified_and_installed_before_runtime_startup", "main.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "fc060f21a7e929f202f8778c525ba8cad2a9df07e02fd784ca789858c4b0196d", "9e8fb79f6e51a4bc1db3ce82c94a6a182bbec476450482928c2d6d14ba6af73d", "4ac4a2e3a59a593bc0255b136438084d31cb19e8b6a409ee548246aad62c8477", 6 => { let source = include_str!("main.rs"); let adapter_preflight = source .find("let sorafs_provider_ingest_preflight = match") .expect("provider-ingest state-free adapter preflight"); let preparation = source .find("prepare_provider_ingest_finalized_archive_v1") .expect("provider-ingest archive preparation"); let sumeragi_start = source .find("let (sumeragi, child) = SumeragiStartArgs") .expect("Sumeragi startup"); irohad_main_exact_check!(bool => adapter_preflight < preparation && preparation < sumeragi_start, "external adapter preflight and archive qualification must fail closed before consensus starts"); let node_state_open = source .find( "let sorafs_node = sorafs_node::NodeHandle::try_new_with_policies_and_runtime_deps", ) .expect("embedded SoraFS durable-state startup"); let checkpoint_injection = source .find("with_provider_ingest_checkpoint_runtime") .expect("provider-ingest checkpoint injection"); irohad_main_exact_check!(bool => adapter_preflight < checkpoint_injection && checkpoint_injection < node_state_open, "provider-ingest external adapters must be qualified before the checkpoint provider can reach NodeHandle or initialize the outbox"); let provider_runtime_start = source .find("let sorafs_provider_ingest_runtime = if let Some") .expect("provider-ingest runtime startup"); irohad_main_exact_check!(bool => sumeragi_start < provider_runtime_start, "the commit-capturing archive must be installed before its runtime reader starts"); let sumeragi_wiring = &source[sumeragi_start..provider_runtime_start]; irohad_main_exact_check!(bool => sumeragi_wiring.contains("provider_ingest_finalized_archive:"), "Sumeragi startup must receive the exact prepared provider-ingest archive"); let runtime_wiring = &source[provider_runtime_start..]; irohad_main_exact_check!(bool => runtime_wiring.contains("sorafs_provider_ingest_finalized_query"), "provider ingest must consume the archive-only finalized query"); irohad_main_exact_check!(bool => runtime_wiring.contains("sorafs_provider_ingest_preflight"), "provider ingest must consume the opaque state-free preflight token"); }; #[test] sync irohad_main_case_0107, "enabled_reputation_runtime_has_no_validator_key_submitter_fallback", "main.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "0ee9a4737f2ac412cb2d1b12164e27320500e0f98fdfc6662bcab7158bc10887", "57d7cbf4375e2c5317f805457a97fdc747aa1e72aa4f9c60393790816698cdf0", "a4c7220d2b281467472f134ee035145cf2fb62e518f173607e7c9d76112b672a", 3 => { let reputation_startup = include_str!("main.rs") .split_once( "let sorafs_reputation_runtime = if let Some(reputation_config) = \`
- prod: crates/irohad/src/runtime_provider_broker/runtime_operation_tests.rs:31 — `broker_logical_case!(#[test] broker_case_0117, "shipped_taira_validator_unit_owns_private_runtime_directory", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "c0eee398ef523cab842dc19914863067e1e36493f7b65e57953400543beadbbd", "70fa086d0cbb3ea10d097209abcdfe559ddc166cefa98f632e7a675050fdc160", 1 => { let unit = include_str!(concat!( env!("CARGO_MANIFEST_DIR"), "/../../configs/soranexus/taira/taira-irohad.service" )); for directive in [ "User=iroha", "Group=iroha", "RuntimeDirectory=iroha", "RuntimeDirectoryMode=0700", ] { assert!( unit.lines().any(|line| line == directive), "shipped validator unit must contain {directive}" ); } });`
- test: crates/irohad/src/runtime_provider_registry.rs:5217 — `let path = Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/irohad/src/soracloud_runtime.rs:19126 — `let path = Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/irohad/src/soracloud_runtime.rs:19133 — `let path = Path::new(env!("CARGO_MANIFEST_DIR"))`
- build: crates/ivm/build.rs:47 — `let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?);`
- build: crates/ivm/build.rs:182 — `let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?);`
- example: crates/ivm/examples/numeric_v1_fixture.rs:22 — `env!("CARGO_MANIFEST_DIR"),`
- prod: crates/ivm/src/bin/gen_abi_hash_doc.rs:22 — `let manifest_dir = env!("CARGO_MANIFEST_DIR");`
- prod: crates/ivm/src/bin/gen_header_doc.rs:128 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- prod: crates/ivm/src/bin/gen_pointer_types_doc.rs:101 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- prod: crates/ivm/src/bin/gen_syscalls_doc.rs:793 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- prod: crates/ivm/src/bin/ivm_fixture_export.rs:91 — `Path::new(env!("CARGO_MANIFEST_DIR"))`
- prod: crates/ivm/src/bin/ivm_prebuild.rs:19 — `let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));`
- prod: crates/ivm/src/predecoder_fixtures.rs:227 — `PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/predecoder/mixed")`
- test: crates/ivm/tests/axt_descriptor_builder.rs:23 — `env!("CARGO_MANIFEST_DIR"),`
- test: crates/ivm/tests/cli_smoke.rs:7 — `let manifest_dir = env!("CARGO_MANIFEST_DIR");`
- test: crates/ivm/tests/cli_smoke.rs:60 — `let manifest_dir = env!("CARGO_MANIFEST_DIR");`
- test: crates/ivm/tests/cli_smoke.rs:97 — `let manifest_dir = env!("CARGO_MANIFEST_DIR");`
- test: crates/ivm/tests/cli_smoke.rs:136 — `let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));`
- test: crates/ivm/tests/docs_consistency.rs:3 — `let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/syscalls.md");`
- test: crates/ivm/tests/ivm_abi_doc_sync.rs:4 — `std::path::Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/ivm/tests/ivm_header_doc_sync.rs:46 — `let source_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/ivm/tests/kotodama.rs:1754 — `let samples_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../kotodama_lang/src/samples");`
- test: crates/ivm/tests/kotodama_argument_record.rs:54 — `let fixture_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/ivm/tests/kotodama_documentation_examples.rs:23 — `let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));`
- test: crates/ivm/tests/numeric_v1_sdk_fixture.rs:16 — `let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/ivm/tests/numeric_v1_sdk_fixture.rs:24 — `let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/ivm/tests/pointer_types_doc_generated.rs:7 — `let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/pointer_abi.md");`
- test: crates/ivm/tests/pointer_types_doc_generated_ivm_md.rs:7 — `std::path::Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/ivm/tests/repository_ivm_artifacts.rs:20 — `Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/ivm/tests/syscalls_doc_generated.rs:7 — `let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/syscalls.md");`
- test: crates/ivm/tests/syscalls_doc_sync.rs:8 — `let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/syscalls.md");`
- test: crates/ivm/tests/syscalls_gas_names.rs:11 — `let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/syscalls.md");`
- test: crates/kotodama_lang/src/diagnostic.rs:899 — `let source_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");`
- test: crates/kotodama_lang/src/doc_consistency.rs:17 — `let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));`
- test: crates/kotodama_lang/src/doc_consistency.rs:223 — `let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));`
- test: crates/kotodama_lang/tests/documentation_fences.rs:13 — `Path::new(env!("CARGO_MANIFEST_DIR"))`
- build: crates/norito/build.rs:22 — `PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set"));`
- prod: crates/norito/src/bin/norito_regen_goldens.rs:11 — `Path::new(env!("CARGO_MANIFEST_DIR"))`
- prod: crates/norito/src/streaming/repo_fixture_test.rs:5 — `let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/norito/tests/aos_ncb_more_golden.rs:199 — `let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);`
- test: crates/norito/tests/json_golden_loader.rs:16 — `Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/norito/tests/ncb_enum_iter_samples.rs:85 — `let path = Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/norito/tests/ncb_enum_iter_samples.rs:610 — `let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(rel_path);`
- test: crates/norito/tests/ncb_enum_iter_samples.rs:721 — `Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/enum_offsets_nested_window.hex");`
- test: crates/norito/tests/ncb_enum_large_fixture.rs:36 — `let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(rel_path);`
- test: crates/sorafs_car/src/bin/da_reconstruct.rs:557 — `let fixture_root = Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/sorafs_car/src/bin/da_reconstruct.rs:864 — `Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/sorafs_car/src/bin/provider_admission_fixtures.rs:1034 — `let committed_dir = Path::new(env!("CARGO_MANIFEST_DIR"))`
- prod: crates/sorafs_car/src/bin/soranet_trustless_verifier.rs:166 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/sorafs_car/src/reference.rs:316 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/sorafs_car/tests/capacity_simulation_toolkit.rs:10 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/sorafs_car/tests/da_reconstruct_cli.rs:11 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/sorafs_car/tests/fetch_cli.rs:55 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/sorafs_car/tests/fetch_cli.rs:899 — `let fixture_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/sorafs_car/tests/fetch_cli.rs:1019 — `let fixture_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/sorafs_car/tests/taikai_viewer_cli.rs:22 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/sorafs_car/tests/trustless_verifier.rs:13 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- prod: crates/sorafs_chunker/src/bin/export_vectors.rs:183 — `let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));`
- test: crates/sorafs_chunker/tests/backpressure.rs:7 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/sorafs_chunker/tests/vectors.rs:10 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/sorafs_manifest/src/bin/sorafs-validate.rs:2991 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/sorafs_manifest/src/reference.rs:6740 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/sorafs_manifest/src/reference_ffi.rs:1876 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/sorafs_manifest/tests/orderbook_fixtures.rs:19 — `env!("CARGO_MANIFEST_DIR"),`
- test: crates/sorafs_manifest/tests/pdp_fixtures.rs:17 — `env!("CARGO_MANIFEST_DIR"),`
- test: crates/sorafs_manifest/tests/por_fixtures.rs:18 — `env!("CARGO_MANIFEST_DIR"),`
- test: crates/sorafs_manifest/tests/provider_admission_fixtures.rs:21 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/sorafs_manifest/tests/replication_order_fixtures.rs:8 — `env!("CARGO_MANIFEST_DIR"),`
- test: crates/sorafs_manifest/tests/sorafs_validate_cli.rs:27 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/sorafs_node/tests/cli.rs:180 — `let base = Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/sorafs_orchestrator/src/lib.rs:7174 — `let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));`
- test: crates/sorafs_orchestrator/src/lib.rs:7283 — `let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));`
- test: crates/sorafs_orchestrator/src/lib.rs:9002 — `let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));`
- test: crates/sorafs_orchestrator/tests/orchestrator_parity.rs:182 — `Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: crates/sorafs_orchestrator/tests/sorafs_cli.rs:2467 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/sorafs_orchestrator/tests/sorafs_cli.rs:3465 — `let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/sorafs_orchestrator/tests/sorafs_cli/pdp.rs:8 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: crates/soranet_pq/tests/kat_vectors.rs:9 — `env!("CARGO_MANIFEST_DIR"),`
- build: integration_tests/build.rs:23 — `let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));`
- test: integration_tests/src/bin/refresh_nexus_streaming_fixtures.rs:447 — `let mut dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));`
- test: integration_tests/src/binary_resolver.rs:172 — `PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")`
- test: integration_tests/src/kagami.rs:193 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: integration_tests/src/sorafs_gateway_capability_refusal.rs:157 — `PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../fixtures/sorafs_gateway/capability_refusal")`
- test: integration_tests/src/sorafs_gateway_conformance.rs:1274 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: integration_tests/tests/asset.rs:281 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: integration_tests/tests/genesis_json.rs:19 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: integration_tests/tests/genesis_json.rs:38 — `let genesis_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../defaults/genesis.json");`
- test: integration_tests/tests/kotodama_examples.rs:84 — `let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: integration_tests/tests/kotodama_examples.rs:135 — `let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: integration_tests/tests/nexus/cbdc_rollout_bundle.rs:11 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: integration_tests/tests/nexus/cbdc_whitelist.rs:27 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: integration_tests/tests/nexus/global_commit.rs:64 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: integration_tests/tests/nexus/lane_registry.rs:13 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: integration_tests/tests/norito_burn_fixture.rs:35 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: integration_tests/tests/privacy_exact12_zk_x509_network.rs:158 — `let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(RESOURCE_CERTIFICATE_RELATIVE_PATH);`
- test: integration_tests/tests/repo.rs:37 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: integration_tests/tests/streaming/mod.rs:442 — `let mut dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));`
- test: mochi/mochi-core/src/compose.rs:1492 — `env!("CARGO_MANIFEST_DIR"),`
- test: mochi/mochi-core/src/compose.rs:1496 — `env!("CARGO_MANIFEST_DIR"),`
- test: mochi/mochi-core/src/compose.rs:1500 — `env!("CARGO_MANIFEST_DIR"),`
- test: mochi/mochi-core/src/compose.rs:1504 — `env!("CARGO_MANIFEST_DIR"),`
- test: mochi/mochi-core/src/compose.rs:1508 — `env!("CARGO_MANIFEST_DIR"),`
- test: mochi/mochi-core/src/supervisor.rs:105 — `env!("CARGO_MANIFEST_DIR"),`
- prod: mochi/mochi-core/src/supervisor.rs:839 — `let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));`
- prod: mochi/mochi-core/src/supervisor.rs:1300 — `let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));`
- prod: mochi/mochi-core/src/torii/tests_part1.rs:1428 — `let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));`
- prod: mochi/mochi-core/src/torii/tests_part1.rs:1442 — `let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));`
- prod: mochi/mochi-core/src/torii/tests_part1.rs:1456 — `let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));`
- prod: mochi/mochi-core/src/torii/tests_part1.rs:1470 — `let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));`
- test: mochi/mochi-integration/src/mock_torii.rs:729 — `let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/torii_replay");`
- test: mochi/mochi-integration/tests/supervisor.rs:172 — `let fixture_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/torii_replay");`
- prod: mochi/mochi-ui-egui/src/gui.rs:121 — `env!("CARGO_MANIFEST_DIR"),`
- prod: mochi/mochi-ui-egui/src/gui.rs:125 — `env!("CARGO_MANIFEST_DIR"),`
- prod: mochi/mochi-ui-egui/src/gui.rs:129 — `env!("CARGO_MANIFEST_DIR"),`
- prod: mochi/mochi-ui-egui/src/gui.rs:133 — `env!("CARGO_MANIFEST_DIR"),`
- prod: mochi/mochi-ui-egui/src/gui.rs:137 — `env!("CARGO_MANIFEST_DIR"),`
- tool: tools/norito_codegen_exporter/src/norito_rpc.rs:91 — `Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: tools/soranet-handshake-harness/tests/fixtures_verify.rs:6 — `let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));`
- test: tools/soranet-handshake-harness/tests/interop_parity.rs:77 — `let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));`
- test: tools/soranet-handshake-harness/tests/perf_gate.rs:173 — `let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));`
- tool: xtask/src/bin/control_plane_mock.rs:362 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- tool: xtask/src/main.rs:14210 — `Path::new(env!("CARGO_MANIFEST_DIR"))`
- tool: xtask/src/nexus.rs:165 — `Path::new(env!("CARGO_MANIFEST_DIR"))`
- tool: xtask/src/sorafs/gateway_fixture.rs:29 — `env!("CARGO_MANIFEST_DIR"),`
- tool: xtask/src/sorafs/gateway_fixture.rs:33 — `env!("CARGO_MANIFEST_DIR"),`
- test: xtask/tests/address_vectors.rs:7 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: xtask/tests/codec_rans_tables.rs:18 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: xtask/tests/da_proof_bench.rs:8 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: xtask/tests/iso_bridge_lint.rs:7 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: xtask/tests/soradns_cli.rs:14 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: xtask/tests/soranet_gateway_m1.rs:11 — `let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: xtask/tests/soranet_gateway_m2.rs:25 — `let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))`
- test: xtask/tests/streaming_bundle_check.rs:11 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`
- test: xtask/tests/streaming_entropy_bench.rs:8 — `PathBuf::from(env!("CARGO_MANIFEST_DIR"))`

## CARGO_NET_OFFLINE (test: 1)

- test: integration_tests/tests/taira_public_localnet.rs:2867 — `let cargo_net_offline = std::env::var("CARGO_NET_OFFLINE")`

## CARGO_PKG_NAME (prod: 3, test: 1)

- prod: crates/iroha_sccp/src/bin/sccp_release_evidence.rs:665 — `crate_name: env!("CARGO_PKG_NAME"),`
- prod: crates/iroha_sccp/src/bin/sccp_release_evidence.rs:680 — `crate_name: env!("CARGO_PKG_NAME").to_owned(),`
- prod: crates/iroha_sccp/src/bin/sccp_release_evidence.rs:744 — `|| identity.crate_name != env!("CARGO_PKG_NAME")`
- test: crates/norito_derive/tests/ui.rs:23 — `let crate_name = env::var("CARGO_PKG_NAME").unwrap_or_else(|_| "norito_derive".to_owned());`

## CARGO_PKG_VERSION (prod: 20, test: 3, tool: 2)

- prod: crates/iroha/src/client.rs:5975 — `map.insert("version".into(), JsonValue::from(env!("CARGO_PKG_VERSION")));`
- prod: crates/iroha_cli/src/commands/sorafs.rs:5681 — `metadata.insert("version".into(), Value::from(env!("CARGO_PKG_VERSION")));`
- prod: crates/iroha_cli/src/main_shared.rs:435 — `#[command(name = env!("CARGO_BIN_NAME"), version = env!("CARGO_PKG_VERSION"), author)]`
- prod: crates/iroha_cli/src/main_shared.rs:1270 — `let client_version = env!("CARGO_PKG_VERSION");`
- test: crates/iroha_cli/src/main_shared.rs:10146 — `&[("version", env!("CARGO_PKG_VERSION"))],`
- test: crates/iroha_cli/tests/cli_smoke.rs:585 — `let expected_version = env!("CARGO_PKG_VERSION");`
- prod: crates/iroha_core/src/bin/pk2_bridge_finality_verify.rs:1284 — `let mut preimage = env!("CARGO_PKG_VERSION").as_bytes().to_vec();`
- prod: crates/iroha_core/src/smartcontracts/isi/offline/kagemusha_terminal_registry_v4.rs:1741 — `env!("CARGO_PKG_VERSION"),`
- prod: crates/iroha_core/src/sumeragi/v2_runner.rs:2400 — `let mut build_preimage = env!("CARGO_PKG_VERSION").as_bytes().to_vec();`
- prod: crates/iroha_js_host/src/lib.rs:4838 — `metadata.insert("version".into(), Value::from(env!("CARGO_PKG_VERSION")));`
- prod: crates/iroha_kagami/src/genesis/generate.rs:486 — `env!("CARGO_PKG_VERSION")`
- prod: crates/iroha_kagami/src/verify.rs:83 — `writeln!(writer, "kagami_version: {}", env!("CARGO_PKG_VERSION"))?;`
- prod: crates/iroha_sccp/src/bin/sccp_release_evidence.rs:666 — `crate_version: env!("CARGO_PKG_VERSION"),`
- prod: crates/iroha_sccp/src/bin/sccp_release_evidence.rs:681 — `crate_version: env!("CARGO_PKG_VERSION").to_owned(),`
- prod: crates/iroha_sccp/src/bin/sccp_release_evidence.rs:745 — `|| identity.crate_version != env!("CARGO_PKG_VERSION")`
- test: crates/iroha_telemetry/src/metrics.rs:5548 — `version: env!("CARGO_PKG_VERSION").to_owned(),`
- prod: crates/iroha_telemetry/src/ws.rs:267 — `env!("CARGO_PKG_VERSION")`
- prod: crates/irohad/src/main.rs:854 — `version = env!("CARGO_PKG_VERSION"),`
- prod: crates/irohad/src/main.rs:14171 — `version = env!("CARGO_PKG_VERSION"),`
- prod: crates/kotodama_lang/src/compiler.rs:121 — `const COMPILER_FINGERPRINT: &str = concat!("kotodama_lang/", env!("CARGO_PKG_VERSION"));`
- prod: crates/musubi/src/command.rs:108 — `version = env!("CARGO_PKG_VERSION"),`
- prod: crates/sorafs_car/src/bin/sorafs_fetch.rs:1164 — `Value::from(env!("CARGO_PKG_VERSION")),`
- prod: crates/sorafs_orchestrator/src/bin/sorafs_cli.rs:177 — `const SORAFS_CLI_VERSION: &str = env!("CARGO_PKG_VERSION");`
- tool: tools/sora-vpn-helper/src/main.rs:72 — `const VERSION: &str = env!("CARGO_PKG_VERSION");`
- tool: tools/telemetry-schema-diff/src/main.rs:221 — `tool_version: format!("telemetry_schema_diff {}", env!("CARGO_PKG_VERSION")),`

## CARGO_TARGET_DIR (prod: 5, test: 7, tool: 2)

- prod: crates/iroha_kagami/src/localnet.rs:4424 — `let target_dir = resolve_target_dir(&repo_root, env::var("CARGO_TARGET_DIR").ok().as_deref());`
- test: crates/iroha_test_network/src/lib.rs:1170 — `if let Ok(path) = std::env::var("CARGO_TARGET_DIR") {`
- test: crates/iroha_test_network/src/lib.rs:2177 — `if let Ok(path) = std::env::var("CARGO_TARGET_DIR") {`
- test: integration_tests/src/binary_resolver.rs:81 — `if let Some(target_root) = std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from)`
- test: integration_tests/src/binary_resolver.rs:234 — `if let Some(target_dir) = std::env::var_os("CARGO_TARGET_DIR") {`
- test: integration_tests/src/kagami.rs:110 — `if let Ok(path) = env::var("CARGO_TARGET_DIR") {`
- test: integration_tests/src/kagami.rs:138 — `if let Ok(path) = env::var("CARGO_TARGET_DIR") {`
- test: integration_tests/tests/taira_public_localnet.rs:2977 — `let target = std::env::var_os("CARGO_TARGET_DIR")`
- prod: mochi/mochi-core/src/supervisor.rs:880 — `let target_root = env::var_os("CARGO_TARGET_DIR")`
- prod: mochi/mochi-core/src/supervisor.rs:1334 — `let target_root = env::var_os("CARGO_TARGET_DIR")`
- prod: mochi/mochi-core/src/supervisor.rs:1380 — `let target_root = env::var_os("CARGO_TARGET_DIR")`
- prod: mochi/mochi-core/src/supervisor.rs:1426 — `let target_root = env::var_os("CARGO_TARGET_DIR")`
- tool: xtask/src/kagami_profiles.rs:1349 — `if let Ok(dir) = std::env::var("CARGO_TARGET_DIR") {`
- tool: xtask/src/mochi.rs:427 — `if let Ok(dir) = env::var("CARGO_TARGET_DIR") {`

## CONNECT_NORITO_SOURCE_REVISION (build: 1)

- build: crates/connect_norito_bridge/build.rs:47 — `env::var("CONNECT_NORITO_SOURCE_REVISION").unwrap_or_else(|_| "unknown".to_owned());`

## CREDENTIALS_DIRECTORY (prod: 1)

- prod: crates/irohad/src/bin/sorafs_external_software_signer.rs:96 — `let directory = env::var_os("CREDENTIALS_DIRECTORY")`

## CRYPTO_SM_INTRINSICS (bench: 1)

- bench: crates/iroha_crypto/benches/sm_perf.rs:191 — `let raw_policy = match std::env::var("CRYPTO_SM_INTRINSICS") {`

## CUDA_HOME (build: 5)

- build: crates/fastpq_prover/build.rs:215 — `env::var_os("CUDA_HOME")`
- build: crates/gpuzstd_cuda/build.rs:94 — `for root in env::var_os("CUDA_HOME")`
- build: crates/gpuzstd_cuda/build.rs:116 — `let root = env::var_os("CUDA_HOME")`
- build: crates/norito/accelerators/jsonstage1_cuda/build.rs:100 — `for root in env::var_os("CUDA_HOME")`
- build: crates/norito/accelerators/jsonstage1_cuda/build.rs:122 — `let root = env::var_os("CUDA_HOME")`

## CUDA_PATH (build: 5)

- build: crates/fastpq_prover/build.rs:216 — `.or_else(|| env::var_os("CUDA_PATH"))`
- build: crates/gpuzstd_cuda/build.rs:96 — `.chain(env::var_os("CUDA_PATH"))`
- build: crates/gpuzstd_cuda/build.rs:117 — `.or_else(|| env::var_os("CUDA_PATH"))`
- build: crates/norito/accelerators/jsonstage1_cuda/build.rs:102 — `.chain(env::var_os("CUDA_PATH"))`
- build: crates/norito/accelerators/jsonstage1_cuda/build.rs:123 — `.or_else(|| env::var_os("CUDA_PATH"))`

## CXX (build: 4)

- build: crates/fastpq_prover/build.rs:264 — `env::var_os("CXX").is_some()`
- build: crates/gpuzstd_cuda/build.rs:149 — `env::var_os("CXX").is_some()`
- build: crates/ivm/build.rs:445 — `env::var_os("CXX").is_some()`
- build: crates/norito/accelerators/jsonstage1_cuda/build.rs:157 — `env::var_os("CXX").is_some()`

## DATASPACE_ADVERSARIAL_ARTIFACT_DIR (test: 1)

- test: integration_tests/tests/nexus/cross_lane.rs:1035 — `if let Ok(dir) = std::env::var("DATASPACE_ADVERSARIAL_ARTIFACT_DIR") {`

## DOCS_RS (build: 1)

- build: crates/norito/build.rs:6 — `if env::var_os("DOCS_RS").is_some() {`

## ENUM_BENCH_N (bench: 1)

- bench: crates/norito/benches/enum_packed_bench.rs:75 — `let n: usize = std::env::var("ENUM_BENCH_N")`

## FASTPQ_METAL_LIB (prod: 2)

- prod: crates/fastpq_prover/src/backend.rs:891 — `option_env!("FASTPQ_METAL_LIB")`
- prod: crates/fastpq_prover/src/metal.rs:2480 — `option_env!("FASTPQ_METAL_LIB")`

## FASTPQ_SKIP_GPU_BUILD (build: 1)

- build: crates/fastpq_prover/build.rs:47 — `if env::var_os("FASTPQ_SKIP_GPU_BUILD").is_some() {`

## FASTPQ_UPDATE_FIXTURES (test: 1)

- test: crates/fastpq_prover/tests/common/mod.rs:14 — `fixture_update_requested_from(std::env::var_os("FASTPQ_UPDATE_FIXTURES").as_deref())`

## GENESIS_DEBUG_MODE (test: 1)

- test: crates/iroha_test_network/examples/genesis_debug.rs:19 — `if let Ok(mode) = std::env::var("GENESIS_DEBUG_MODE") {`

## GENESIS_DEBUG_PAYLOAD (test: 1)

- test: crates/iroha_test_network/examples/genesis_debug.rs:149 — `let payload = std::env::var("GENESIS_DEBUG_PAYLOAD")`

## GITHUB_STEP_SUMMARY (prod: 2)

- prod: crates/iroha_crypto/src/bin/gost_perf_check.rs:32 — `let summary_target = env::var_os("GITHUB_STEP_SUMMARY").map(PathBuf::from);`
- prod: crates/iroha_crypto/src/bin/sm_perf_check.rs:205 — `summary_target: env::var_os("GITHUB_STEP_SUMMARY").map(PathBuf::from),`

## GIT_COMMIT_HASH (prod: 3)

- prod: crates/iroha_core/src/bin/pk2_bridge_finality_verify.rs:1286 — `option_env!("GIT_COMMIT_HASH")`
- prod: crates/iroha_core/src/smartcontracts/isi/offline/kagemusha_terminal_registry_v4.rs:1742 — `option_env!("GIT_COMMIT_HASH").unwrap_or("unknown"),`
- prod: crates/iroha_core/src/sumeragi/v2_runner.rs:2402 — `option_env!("GIT_COMMIT_HASH")`

## GPUZSTD_CUDA_ARCH (build: 1)

- build: crates/gpuzstd_cuda/build.rs:50 — `if let Some(arch_flag) = env::var_os("GPUZSTD_CUDA_ARCH") {`

## GPUZSTD_CUDA_REQUIRE (test: 3)

- test: crates/gpuzstd_cuda/src/lib.rs:325 — `if std::env::var_os("GPUZSTD_CUDA_REQUIRE").is_some() {`
- test: crates/gpuzstd_cuda/src/lib.rs:756 — `if std::env::var_os("GPUZSTD_CUDA_REQUIRE").is_none() {`
- test: crates/norito/src/core/gpu_zstd.rs:723 — `std::env::var_os("GPUZSTD_CUDA_REQUIRE").is_some()`

## GPUZSTD_CUDA_SKIP_BUILD (build: 1)

- build: crates/gpuzstd_cuda/build.rs:20 — `if env::var_os("GPUZSTD_CUDA_SKIP_BUILD").is_some() {`

## HOME (prod: 6, tool: 1)

- prod: crates/iroha/src/config.rs:62 — `env::var_os("HOME").map(PathBuf::from)`
- prod: crates/irohad/src/soracloud_runtime.rs:15801 — `if let Some(home) = std::env::var_os("HOME") {`
- prod: crates/musubi/src/cache.rs:170 — `std::env::var_os("HOME").map(PathBuf::from),`
- prod: crates/musubi/src/cache.rs:187 — `std::env::var_os("HOME").map(PathBuf::from),`
- prod: crates/musubi/src/command.rs:3214 — `let root = std::env::var_os("HOME").map(PathBuf::from).map(|path| {`
- prod: crates/musubi/src/command.rs:3225 — `std::env::var_os("HOME")`
- tool: tools/sora-vpn-helper/src/main.rs:2259 — `if let Some(home) = env::var_os("HOME") {`

## HOST_CXX (build: 4)

- build: crates/fastpq_prover/build.rs:265 — `|| env::var_os("HOST_CXX").is_some()`
- build: crates/gpuzstd_cuda/build.rs:150 — `|| env::var_os("HOST_CXX").is_some()`
- build: crates/ivm/build.rs:446 — `|| env::var_os("HOST_CXX").is_some()`
- build: crates/norito/accelerators/jsonstage1_cuda/build.rs:158 — `|| env::var_os("HOST_CXX").is_some()`

## IROHA_ACCOUNT_ID (prod: 1)

- prod: mochi/mochi-core/src/bootstrap.rs:267 — `account_id: std::env::var("IROHA_ACCOUNT_ID").ok(),`

## IROHA_ALLOW_NET (test: 1)

- test: crates/izanami/src/chaos.rs:7809 — `.or_else(|_| std::env::var("IROHA_ALLOW_NET"))`

## IROHA_API_BASE (prod: 1)

- prod: mochi/mochi-core/src/bootstrap.rs:260 — `api_base: std::env::var("IROHA_API_BASE")`

## IROHA_CHAIN_ID (prod: 1)

- prod: mochi/mochi-core/src/bootstrap.rs:265 — `chain_id: std::env::var("IROHA_CHAIN_ID")`

## IROHA_CONF_GAS_SEED (test: 1)

- test: crates/iroha_test_samples/src/lib.rs:78 — `std::env::var("IROHA_CONF_GAS_SEED").ok()`

## IROHA_CONNECT_ACCOUNT_SEED_HEX (example: 1)

- example: crates/iroha_torii_shared/examples/connect_wallet.rs:78 — `let account_seed_hex = std::env::var("IROHA_CONNECT_ACCOUNT_SEED_HEX")`

## IROHA_CONNECT_RECIPIENT_FIXTURE_STAGE (test: 1)

- test: crates/connect_norito_bridge/src/kagemusha_bridge_tests/tests/recipient_fixture_owner.rs:31 — `let Some(raw_stage) = env::var_os("IROHA_CONNECT_RECIPIENT_FIXTURE_STAGE") else {`

## IROHA_DA_SPOOL_DIR (test: 1)

- test: crates/iroha_core/src/state.rs:27429 — `std::env::var_os("IROHA_DA_SPOOL_DIR").map(std::path::PathBuf::from)`

## IROHA_DEBUG_GENESIS_PATH (prod: 3)

- prod: crates/iroha_genesis/src/genesis_manifest_tests.rs:635 — `let path = env::var("IROHA_DEBUG_GENESIS_PATH")`
- prod: crates/iroha_genesis/src/genesis_manifest_tests.rs:683 — `let path = env::var("IROHA_DEBUG_GENESIS_PATH")`
- prod: crates/iroha_genesis/src/genesis_manifest_tests.rs:708 — `let path = env::var("IROHA_DEBUG_GENESIS_PATH")`

## IROHA_DEBUG_SIGNED_GENESIS_PATH (prod: 1)

- prod: crates/iroha_genesis/src/genesis_manifest_tests.rs:657 — `let path = env::var("IROHA_DEBUG_SIGNED_GENESIS_PATH")`

## IROHA_DPN_VALIDATOR_RELEASE_COMMIT (test: 1)

- test: crates/iroha_telemetry/src/metrics.rs:5552 — `dpn_validator_release_commit: option_env!("IROHA_DPN_VALIDATOR_RELEASE_COMMIT")`

## IROHA_DUMP_MANIFEST_JSON (test: 1)

- test: crates/iroha_data_model/src/nexus/manifest.rs:1148 — `if std::env::var_os("IROHA_DUMP_MANIFEST_JSON").is_some() {`

## IROHA_GENESIS_FILE (test: 1)

- test: crates/iroha_core/tests/check_genesis_sig.rs:21 — `let genesis_path = std::env::var("IROHA_GENESIS_FILE")`

## IROHA_GENESIS_PUBLIC_KEY (test: 1)

- test: crates/iroha_core/tests/check_genesis_sig.rs:23 — `let pub_key_str = std::env::var("IROHA_GENESIS_PUBLIC_KEY").unwrap_or_else(|_| {`

## IROHA_GIT_COMMIT_HASH (build: 1, prod: 6, test: 1)

- build: crates/iroha_core/build.rs:139 — `let commit = env::var("IROHA_GIT_COMMIT_HASH").ok()?;`
- prod: crates/iroha_core/src/bin/pk2_bridge_finality_verify.rs:58 — `const BUILD_SOURCE_ID: Option<&str> = option_env!("IROHA_GIT_COMMIT_HASH");`
- prod: crates/iroha_core/src/bin/pk2_bridge_finality_verify.rs:2139 — `assert_eq!(embedded, option_env!("IROHA_GIT_COMMIT_HASH"));`
- prod: crates/iroha_core/src/smartcontracts/isi/offline/kagemusha_terminal_registry_v4.rs:1743 — `option_env!("IROHA_GIT_COMMIT_HASH").unwrap_or("unknown"),`
- prod: crates/iroha_js_host/src/lib.rs:843 — `option_env!("IROHA_GIT_COMMIT_HASH")`
- test: crates/iroha_js_host/src/lib.rs:15266 — `iroha_js_host_logical_case!(#[test] sync iroha_js_host_case_0134, "lib.rs", "embedded_source_revision_reports_the_build_marker", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "c84936224d32f0993a1bcc56d8a4730ce77b13e0d787d075cc26bf98454886ce", "99acc4cdc4690e608558fe80c744d98453ac35ba9a4a7bf54040b65578a3b4a2", "b70e88fbf75a7c8495f1161cc6fd2d32f6e5dad197ca4e038870dbbf6dd7e7d9", 1 => { assert_eq!( embedded_source_revision(), option_env!("IROHA_GIT_COMMIT_HASH").unwrap_or("unknown") ); });`
- prod: crates/iroha_kagami/src/main.rs:50 — `const BUILD_SOURCE_ID: Option<&str> = option_env!("IROHA_GIT_COMMIT_HASH");`
- prod: crates/irohad/src/main.rs:197 — `const BUILD_SOURCE_ID: Option<&str> = option_env!("IROHA_GIT_COMMIT_HASH");`

## IROHA_INROU_LINUX_KVM (test: 3)

- test: crates/irohad/src/soracloud_runtime.rs:19801 — `if std::env::var("IROHA_INROU_LINUX_KVM").ok().as_deref() != Some("1") {`
- test: crates/irohad/src/soracloud_runtime.rs:29109 — `|| std::env::var("IROHA_INROU_LINUX_KVM").ok().as_deref() != Some("1")`
- test: crates/irohad/src/soracloud_runtime.rs:29270 — `|| std::env::var("IROHA_INROU_LINUX_KVM").ok().as_deref() != Some("1")`

## IROHA_INROU_LINUX_KVM_INITRD_IMAGE (test: 2)

- test: crates/irohad/src/soracloud_runtime.rs:29120 — `let initrd_image = std::env::var("IROHA_INROU_LINUX_KVM_INITRD_IMAGE")`
- test: crates/irohad/src/soracloud_runtime.rs:29281 — `let initrd_image = std::env::var("IROHA_INROU_LINUX_KVM_INITRD_IMAGE")`

## IROHA_INROU_PORTABLE (test: 3)

- test: crates/irohad/src/soracloud_runtime.rs:19863 — `if std::env::var("IROHA_INROU_PORTABLE").ok().as_deref() != Some("1") {`
- test: crates/irohad/src/soracloud_runtime.rs:28731 — `|| std::env::var("IROHA_INROU_PORTABLE").ok().as_deref() != Some("1")`
- test: crates/irohad/src/soracloud_runtime.rs:28917 — `|| std::env::var("IROHA_INROU_PORTABLE").ok().as_deref() != Some("1")`

## IROHA_INROU_PORTABLE_ACCEL (prod: 1)

- prod: crates/irohad/src/soracloud_runtime.rs:845 — `portable_vm_accel_from(std::env::var("IROHA_INROU_PORTABLE_ACCEL").ok().as_deref())`

## IROHA_INROU_PORTABLE_INITRD_IMAGE (test: 1, tool: 1)

- test: crates/irohad/src/soracloud_runtime.rs:28742 — `let initrd_image = std::env::var("IROHA_INROU_PORTABLE_INITRD_IMAGE")`
- tool: xtask/src/soracloud_inrou.rs:120 — `if let Ok(value) = env::var("IROHA_INROU_PORTABLE_INITRD_IMAGE")`

## IROHA_INROU_PORTABLE_SMOKE_ENTRYPOINT (test: 1)

- test: crates/irohad/src/soracloud_runtime.rs:28928 — `let external_entrypoint = std::env::var("IROHA_INROU_PORTABLE_SMOKE_ENTRYPOINT")`

## IROHA_INROU_PORTABLE_SMOKE_HEALTHCHECK (test: 1)

- test: crates/irohad/src/soracloud_runtime.rs:28930 — `let external_healthcheck = std::env::var("IROHA_INROU_PORTABLE_SMOKE_HEALTHCHECK")`

## IROHA_KAGAMI_LOCALNET_KEEP (test: 1)

- test: integration_tests/tests/sumeragi_kagami_localnet.rs:82 — `if std::env::var_os("IROHA_KAGAMI_LOCALNET_KEEP").is_some() {`

## IROHA_MCP_URL (prod: 1)

- prod: mochi/mochi-core/src/bootstrap.rs:264 — `mcp_url: std::env::var("IROHA_MCP_URL").ok().or_else(|| {mcp_url}),`

## IROHA_METRICS_PANIC_ON_DUPLICATE (test: 2)

- test: crates/iroha_telemetry/src/metrics.rs:12103 — `std::env::var("IROHA_METRICS_PANIC_ON_DUPLICATE")`
- test: crates/iroha_torii/tests/metrics_registry.rs:34 — `std::env::var("IROHA_METRICS_PANIC_ON_DUPLICATE").unwrap_or_else(|_| "0".to_string());`

## IROHA_PRIVATE_KEY (prod: 1)

- prod: mochi/mochi-core/src/bootstrap.rs:268 — `private_key: std::env::var("IROHA_PRIVATE_KEY").ok(),`

## IROHA_REALISTIC_30TPS_LOAD_KIND (test: 1)

- test: integration_tests/tests/sumeragi_localnet_smoke.rs:622 — `let Some(raw) = std::env::var("IROHA_REALISTIC_30TPS_LOAD_KIND")`

## IROHA_REALISTIC_30TPS_LOG_LEVEL (test: 1)

- test: integration_tests/tests/sumeragi_localnet_smoke.rs:2951 — `std::env::var("IROHA_REALISTIC_30TPS_LOG_LEVEL").unwrap_or_else(|_| "WARN".into());`

## IROHA_RELEASE_SOURCE_MANIFEST_SHA256 (test: 1)

- test: integration_tests/tests/taira_public_localnet.rs:2852 — `let manifest = std::env::var("IROHA_RELEASE_SOURCE_MANIFEST_SHA256")`

## IROHA_RUN_IGNORED (test: 41)

- test: crates/iroha_core/tests/check_genesis_sig.rs:16 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: crates/iroha_core/tests/gov_finalize_real_vk.rs:8 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: crates/iroha_core/tests/gov_zk_ballot_lock_verified.rs:11 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: crates/iroha_core/tests/gov_zk_ballot_real_vk.rs:11 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: crates/iroha_core/tests/zk_roots_get_cap.rs:45 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: crates/iroha_core/tests/zk_vote_get_tally.rs:49 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: crates/iroha_data_model/tests/model_derive_repro.rs:14 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: crates/iroha_data_model/tests/model_derive_repro.rs:36 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: crates/iroha_data_model/tests/model_derive_repro.rs:57 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: crates/iroha_data_model/tests/model_derive_repro.rs:83 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: crates/iroha_torii/tests/contracts_call_integration.rs:548 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: crates/iroha_torii/tests/contracts_call_integration.rs:956 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: crates/iroha_torii/tests/contracts_call_integration.rs:1031 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: crates/iroha_torii/tests/contracts_call_integration.rs:1139 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: crates/iroha_torii/tests/contracts_call_integration.rs:1269 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: crates/iroha_torii/tests/contracts_call_integration.rs:1383 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: crates/iroha_torii/tests/contracts_call_integration.rs:1499 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: crates/iroha_torii/tests/contracts_call_integration.rs:1621 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: crates/iroha_torii/tests/contracts_call_integration.rs:1712 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: crates/iroha_torii/tests/contracts_call_integration.rs:1832 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: crates/iroha_torii/tests/contracts_call_integration.rs:1977 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: crates/iroha_torii/tests/gov_enact_handler.rs:23 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: crates/iroha_torii/tests/gov_mode_mismatch_and_autoclose.rs:44 — `if env::var("IROHA_RUN_IGNORED").ok().as_deref() == Some("1") {`
- test: crates/iroha_torii/tests/gov_protected_endpoints.rs:16 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: crates/iroha_torii/tests/gov_protected_endpoints_router.rs:21 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: crates/iroha_torii/tests/gov_read_endpoints_router.rs:42 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: crates/irohad/src/soracloud_runtime.rs:19795 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: crates/irohad/src/soracloud_runtime.rs:19857 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: crates/irohad/src/soracloud_runtime.rs:28730 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1")`
- test: crates/irohad/src/soracloud_runtime.rs:28916 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1")`
- test: crates/irohad/src/soracloud_runtime.rs:29108 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1")`
- test: crates/irohad/src/soracloud_runtime.rs:29269 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1")`
- test: crates/ivm/tests/beep_test.rs:7 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: crates/ivm/tests/kotodama_struct_fields.rs:13 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: crates/ivm/tests/zk_roots_and_vote_syscalls.rs:8 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: crates/ivm/tests/zk_roots_and_vote_syscalls.rs:42 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: integration_tests/tests/permissions.rs:303 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: integration_tests/tests/permissions.rs:482 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: integration_tests/tests/permissions.rs:559 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: integration_tests/tests/pipeline_block_rejected.rs:18 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`
- test: integration_tests/tests/sorting.rs:46 — `if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {`

## IROHA_RUN_ZK_WRAPPERS (test: 1)

- test: crates/ivm/tests/kotodama_wrappers.rs:4 — `std::env::var("IROHA_RUN_ZK_WRAPPERS").ok().as_deref() == Some("1")`

## IROHA_SCCP_BUILD_FEATURES (prod: 1)

- prod: crates/iroha_sccp/src/bin/sccp_release_evidence.rs:595 — `env!("IROHA_SCCP_BUILD_FEATURES")`

## IROHA_SCCP_BUILD_PROFILE (prod: 2)

- prod: crates/iroha_sccp/src/bin/sccp_release_evidence.rs:668 — `build_profile: env!("IROHA_SCCP_BUILD_PROFILE"),`
- prod: crates/iroha_sccp/src/bin/sccp_release_evidence.rs:683 — `build_profile: env!("IROHA_SCCP_BUILD_PROFILE").to_owned(),`

## IROHA_SCCP_BUILD_TARGET (prod: 2)

- prod: crates/iroha_sccp/src/bin/sccp_release_evidence.rs:669 — `target_triple: env!("IROHA_SCCP_BUILD_TARGET"),`
- prod: crates/iroha_sccp/src/bin/sccp_release_evidence.rs:684 — `target_triple: env!("IROHA_SCCP_BUILD_TARGET").to_owned(),`

## IROHA_SCCP_RUSTC_VERSION (prod: 2)

- prod: crates/iroha_sccp/src/bin/sccp_release_evidence.rs:670 — `rustc_version: env!("IROHA_SCCP_RUSTC_VERSION"),`
- prod: crates/iroha_sccp/src/bin/sccp_release_evidence.rs:685 — `rustc_version: env!("IROHA_SCCP_RUSTC_VERSION").to_owned(),`

## IROHA_SKIP_BIND_CHECKS (test: 1)

- test: crates/iroha_test_network/src/lib.rs:8081 — `if std::env::var_os("IROHA_SKIP_BIND_CHECKS").is_none() {`

## IROHA_SM_CLI (test: 1)

- test: crates/iroha_crypto/tests/sm_cli_matrix.rs:47 — `let configured = env::var("IROHA_SM_CLI").ok().map(|value| {`

## IROHA_STARTUP_TRACE (prod: 1)

- prod: crates/irohad/src/main.rs:200 — `env::var_os("IROHA_STARTUP_TRACE").is_some()`

## IROHA_SWIFT_UNSHIELD_ATTACHMENT_PATH (test: 1)

- test: crates/iroha_core/tests/swift_confidential_unshield_redeem.rs:21 — `let Ok(path) = env::var("IROHA_SWIFT_UNSHIELD_ATTACHMENT_PATH") else {`

## IROHA_TAIRA_EVIDENCE_PATH (test: 1)

- test: integration_tests/tests/taira_public_localnet.rs:2894 — `let raw = std::env::var("IROHA_TAIRA_EVIDENCE_PATH")`

## IROHA_TAIRA_KEEP_LOCALNET (test: 2)

- test: integration_tests/tests/taira_public_localnet.rs:2937 — `if std::env::var_os("IROHA_TAIRA_KEEP_LOCALNET").is_some() {`
- test: integration_tests/tests/taira_public_localnet.rs:2946 — `if std::env::var_os("IROHA_TAIRA_KEEP_LOCALNET").is_some() {`

## IROHA_TAIRA_SIM_SEED (test: 1)

- test: integration_tests/tests/taira_public_localnet.rs:659 — `let seed = std::env::var("IROHA_TAIRA_SIM_SEED")`

## IROHA_TEST_BUILD_PROFILE (test: 2)

- test: integration_tests/src/binary_resolver.rs:180 — `std::env::var("IROHA_TEST_BUILD_PROFILE").ok().as_deref(),`
- test: integration_tests/tests/taira_public_localnet.rs:2863 — `let build_profile = std::env::var("IROHA_TEST_BUILD_PROFILE")`

## IROHA_TEST_CLIENT_TTL_MS (debug: 1, test: 4)

- test: integration_tests/tests/sumeragi_localnet_smoke.rs:2930 — `let previous_ttl = std::env::var_os("IROHA_TEST_CLIENT_TTL_MS");`
- debug: integration_tests/tests/sumeragi_localnet_smoke.rs:3836 — `sumeragi_localnet_logical_case!(#[tokio::test(flavor = "multi_thread", worker_threads = 4)] #[allow(clippy::too_many_lines)] async_result sumeragi_localnet_case_0004, "permissioned_localnet_reaches_100_blocks", "integration_tests/tests/sumeragi_localnet_smoke.rs", "0ff52e3f8b6aeab7e40f03cb4f15e855051715ab544e8c1e409e512d39f6cfe0", "5a6ba91fb2f243fe69c0f59391b663da1a9caef847434e0a525d3ee078887f62", "a7aff02f4b51b4e9e5daf010e5302436e495da894d7f095db2f20a68273cf8e5", "9bb7628011ac2e1c5527aa2d8115b55a9c3865111fc83ee16634888970e121ba", 6 => { init_instruction_registry(); let _guard = LOCALNET_SMOKE_GUARD .get_or_init(|| Mutex::new(())) .lock() .await; let previous_ttl = std::env::var_os("IROHA_TEST_CLIENT_TTL_MS"); set_env_var( "IROHA_TEST_CLIENT_TTL_MS", SOAK_CLIENT_TTL.as_millis().to_string(), ); let builder = NetworkBuilder::new() .with_peers(4) .with_auto_populated_trusted_peers() .with_real_genesis_keypair() .with_block_cadence(SMOKE_PIPELINE_TIME) .with_genesis_instruction(SetParameter::new(Parameter::Block( BlockParameter::MaxTransactions(nonzero!(1_u64)), ))) .with_permissioned_consensus() .with_config_layer(|layer| { layer .write(["network", "transaction_gossip_period_ms"], 200_i64) .write(["network", "transaction_gossip_public_target_cap"], 3_i64) .write( ["network", "transaction_gossip_restricted_target_cap"], 3_i64, ) .write( ["network", "transaction_gossip_restricted_fallback"], "public_overlay", ) .write( ["network", "transaction_gossip_restricted_public_payload"], "forward", ) .write(["network", "p2p_post_queue_cap"], 8192_i64) .write(["network", "p2p_queue_cap_high"], 16384_i64) .write(["network", "p2p_queue_cap_low"], 65536_i64) .write(["network", "disconnect_on_post_overflow"], false) .write( ["sumeragi", "advanced", "pacemaker", "max_backoff_ms"], 2_000_i64, ) .write( ["sumeragi", "advanced", "pacemaker", "rtt_floor_multiplier"], 1_i64, ); }); let result: Result<()> = async { let Some(network) = sandbox::start_network_async_or_skip( builder, stringify!(permissioned_localnet_reaches_100_blocks), ) .await? else { return Ok(()); }; wait_for_status_responses(&network, Duration::from_secs(30)).await?; let baseline_statuses = collect_statuses(&network, STATUS_POLL_TIMEOUT).await?; let baseline_height = baseline_statuses .iter() .map(|status| status.blocks) .min() .unwrap_or_default(); let warmup_height = baseline_height.saturating_add(1); for peer in network.peers() { let message = format!("localnet warmup block {}", peer.mnemonic()); peer.client() .submit::<InstructionBox>(Log::new(Level::INFO, message).into(), iroha::data_model::transaction::FeePaymentIntent::authority(Vec::new(), None)) .wrap_err_with(|| { format!("failed to submit warmup log instruction to {}", peer.mnemonic()) })?; } wait_for_converged_height(&network, warmup_height, Duration::from_secs(45)).await?; let warmup_statuses = collect_statuses(&network, STATUS_POLL_TIMEOUT).await?; let baseline_height = warmup_statuses .iter() .map(|status| status.blocks) .min() .unwrap_or_default(); let target_blocks = if cfg!(debug_assertions) { 30_u64 } else { 100_u64 }; let target_height = baseline_height.saturating_add(target_blocks); let peers = network.peers(); ensure!(!peers.is_empty(), "network must have at least one peer"); let peer_count = peers.len(); let sequence_key = Name::from_str("tx_sequence").expect("tx_sequence metadata key"); let debug_multiplier = if cfg!(debug_assertions) { 3 } else { 1 }; let timeout = scale_duration( scale_duration(network.block_cadence(), target_blocks.saturating_mul(3)) .saturating_add(Duration::from_secs(30)), debug_multiplier, ); let per_block_timeout = scale_duration( scale_duration(network.block_cadence(), 8).saturating_add(Duration::from_secs(4)), debug_multiplier, ); let start = Instant::now(); let mut next_height = baseline_height; for idx in 0..target_blocks { let peer = &peers[usize::try_from(idx).unwrap_or(0) % peer_count]; let message = format!("localnet block {idx} via {}", peer.mnemonic()); let mut metadata = Metadata::default(); metadata.insert(sequence_key.clone(), idx.saturating_add(1)); peer.client() .submit_with_metadata::<InstructionBox>( Log::new(Level::INFO, message).into(), iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None), metadata, ) .wrap_err_with(|| { format!( "failed to submit log instruction {idx} to {}", peer.mnemonic() ) })?; next_height = next_height.saturating_add(1); let remaining = timeout.saturating_sub(start.elapsed()); let block_timeout = if remaining < per_block_timeout { remaining } else { per_block_timeout }; let deadline = Instant::now() + block_timeout; let mut last_snapshot: Vec<StatusSnapshot> = Vec::new(); let mut last_log = Instant::now() .checked_sub(STATUS_LOG_INTERVAL) .unwrap_or_else(Instant::now); loop { match collect_statuses(&network, STATUS_POLL_TIMEOUT).await { Ok(statuses) => { let snapshot: Vec<StatusSnapshot> = statuses.iter().map(StatusSnapshot::from_status).collect(); if snapshot != last_snapshot || last_log.elapsed() >= STATUS_LOG_INTERVAL { eprintln!( "localnet status snapshot (target_height={next_height}): {snapshot:?}" ); last_log = Instant::now(); } last_snapshot = snapshot; let max_height = statuses .iter() .map(|status| status.blocks) .max() .unwrap_or_default(); if max_height >= next_height { break; } if Instant::now() >= deadline { return Err(eyre!( "height failed to reach {next_height} within {:?}: last_snapshot={last_snapshot:?}", block_timeout )); } } Err(err) => { if Instant::now() >= deadline { return Err(eyre!( "height failed to reach {next_height} within {:?}: last_snapshot={last_snapshot:?}, last_error={err:?}", block_timeout )); } } } sleep(Duration::from_millis(200)).await; } } let remaining = timeout.saturating_sub(start.elapsed()); let catch_up_timeout = per_block_timeout.min(remaining); if catch_up_timeout > Duration::ZERO { let deadline = Instant::now() + catch_up_timeout; let mut last_snapshot: Vec<StatusSnapshot> = Vec::new(); let mut last_log = Instant::now() .checked_sub(STATUS_LOG_INTERVAL) .unwrap_or_else(Instant::now); loop { match collect_statuses(&network, STATUS_POLL_TIMEOUT).await { Ok(statuses) => { let snapshot: Vec<StatusSnapshot> = statuses.iter().map(StatusSnapshot::from_status).collect(); if snapshot != last_snapshot || last_log.elapsed() >= STATUS_LOG_INTERVAL { eprintln!( "localnet catch-up snapshot (target_height={target_height}): {snapshot:?}" ); last_log = Instant::now(); } last_snapshot = snapshot; if statuses .iter() .all(|status| status.blocks >= target_height) { break; } if Instant::now() >= deadline { return Err(eyre!( "peers failed to catch up to {target_height} within {:?}: last_snapshot={last_snapshot:?}", catch_up_timeout )); } } Err(err) => { if Instant::now() >= deadline { return Err(eyre!( "peers failed to catch up to {target_height} within {:?}: last_snapshot={last_snapshot:?}, last_error={err:?}", catch_up_timeout )); } } } sleep(Duration::from_millis(200)).await; } } let elapsed = start.elapsed(); ensure!( elapsed <= timeout, "block production exceeded bound: elapsed={:?}", elapsed ); let after_statuses = collect_statuses(&network, STATUS_POLL_TIMEOUT).await?; ensure!( after_statuses .iter() .all(|status| status.blocks >= target_height), "not all peers reached target height {target_height}: {after_statuses:?}" ); network.shutdown().await; Ok(()) } .await; if let Some(previous_ttl) = previous_ttl { set_env_var("IROHA_TEST_CLIENT_TTL_MS", previous_ttl); } else { remove_env_var("IROHA_TEST_CLIENT_TTL_MS"); } if sandbox::handle_result(result, stringify!(permissioned_localnet_reaches_100_blocks))? .is_none() { return Ok(()); } Ok(()) });`
- test: integration_tests/tests/sumeragi_localnet_smoke.rs:3842 — `sumeragi_localnet_external_case_body!("permissioned_localnet_soak_thousands", "integration_tests/tests/sumeragi_localnet_smoke.rs", "3855264c493649be21908f940dc2b21442cc1884ed9a77bac8a73d0e9cc58611", "732ab8a163aa81227b79cd1f2de827ee5c8a3baa36ed0d42f82d15216811770a", "aa3eac5bd530d06000f9e002201285cb6009ded2fad51310f9cee980ec35f775", "6cedada5f33fcaf4f9df2db6373a090fa4d04339c320b14920c61f025ca4c14d", 3 => { init_instruction_registry(); let _guard = LOCALNET_SMOKE_GUARD .get_or_init(|| Mutex::new(())) .lock() .await; let soak_block_time_ms = env_or_default("IROHA_SOAK_BLOCK_TIME_MS", SOAK_BLOCK_TIME_MS); let soak_commit_time_ms = env_or_default("IROHA_SOAK_COMMIT_TIME_MS", SOAK_COMMIT_TIME_MS).max(soak_block_time_ms); let soak_max_secs_per_block = env_or_default_f64("IROHA_SOAK_MAX_SEC_PER_BLOCK", 1.0); let previous_ttl = std::env::var_os("IROHA_TEST_CLIENT_TTL_MS"); // Extend TTL so early transactions do not expire during the soak run.`
- test: integration_tests/tests/sumeragi_localnet_smoke.rs:3854 — `sumeragi_localnet_external_case_body!("permissioned_localnet_throughput_10k_tps", "integration_tests/tests/sumeragi_localnet_smoke.rs", "9e77807dddcf6ad9c059a4771045d822e33bf692e19609379ff6cb993f7014dd", "f429f5f6e4916c8dd0181b37ebfa15ee68d907c1a9d814277d9566d4eb6481d5", "66ad97553474d17c4fd49a318a43a246c503241429451ec1c25c3a242ff60109", "33b8e2cd32d431cd0a873d8c75998766006c01aa5bd91f6dcb45b9b321474ad7", 13 => { init_instruction_registry(); let _guard = LOCALNET_SMOKE_GUARD .get_or_init(|| Mutex::new(())) .lock() .await; let previous_ttl = std::env::var_os("IROHA_TEST_CLIENT_TTL_MS"); set_env_var( "IROHA_TEST_CLIENT_TTL_MS", THROUGHPUT_CLIENT_TTL.as_millis().to_string(), ); let throughput_rbc_encoding = std::env::var("IROHA_THROUGHPUT_RBC_ENCODING").unwrap_or_else(|_| "plain".to_owned()); let throughput_rbc_data_shards = env_or_default("IROHA_THROUGHPUT_RBC_DATA_SHARDS", 4); let throughput_rbc_parity_shards = env_or_default("IROHA_THROUGHPUT_RBC_PARITY_SHARDS", 2); let throughput_rbc_encoding_for_config = throughput_rbc_encoding.clone(); let builder = NetworkBuilder::new() .with_peers(7) .with_auto_populated_trusted_peers() .with_real_genesis_keypair() .with_block_cadence(THROUGHPUT_PIPELINE_TIME) .with_genesis_instruction(SetParameter::new(Parameter::Block( BlockParameter::MaxTransactions(nonzero!(THROUGHPUT_BLOCK_MAX_TXS)), ))) .with_permissioned_consensus() .with_config_layer(move |layer| { let layer = layer .write( ["sumeragi", "advanced", "rbc", "encoding"], throughput_rbc_encoding_for_config.as_str(), ) .write(["network", "transaction_gossip_period_ms"], 200_i64) .write(["network", "transaction_gossip_public_target_cap"], 3_i64) .write( ["network", "transaction_gossip_restricted_target_cap"], 3_i64, ) .write( ["network", "transaction_gossip_restricted_fallback"], "public_overlay", ) .write( ["network", "transaction_gossip_restricted_public_payload"], "forward", ) .write(["network", "p2p_post_queue_cap"], 8192_i64) .write(["network", "p2p_queue_cap_high"], 16384_i64) .write(["network", "p2p_queue_cap_low"], 65536_i64) .write(["network", "disconnect_on_post_overflow"], false) // Keep the generated-load run focused on consensus/network stability. The`
- test: integration_tests/tests/sumeragi_localnet_smoke.rs:3867 — `sumeragi_localnet_external_case_body!("npos_localnet_throughput_10k_tps", "integration_tests/tests/sumeragi_localnet_smoke.rs", "ee81675226e66e34b4950a1f0cffa163892c2ad7016e4583d0254110d0e07376", "712154f252bfc5764621c9b01cc18b2326838340b72c96a563d7ca08362d8ce6", "0b6b90548de29d13432c5f3aa52d799e1fa1e57e0b854ceffdb62ca97c82bb4a", "701865c09b3470dc626135dce224feac097033413faf562ff4339cab0a669cac", 13 => { init_instruction_registry(); let _guard = LOCALNET_SMOKE_GUARD .get_or_init(|| Mutex::new(())) .lock() .await; let previous_ttl = std::env::var_os("IROHA_TEST_CLIENT_TTL_MS"); set_env_var( "IROHA_TEST_CLIENT_TTL_MS", THROUGHPUT_CLIENT_TTL.as_millis().to_string(), ); let npos_params = SumeragiNposParameters::default(); let builder = NetworkBuilder::new() .with_peers(7) .with_auto_populated_trusted_peers() .with_real_genesis_keypair() .with_block_cadence(THROUGHPUT_PIPELINE_TIME) .with_genesis_instruction(SetParameter::new(Parameter::Block( BlockParameter::MaxTransactions(nonzero!(THROUGHPUT_BLOCK_MAX_TXS)), ))) .with_genesis_instruction(SetParameter::new(Parameter::Custom( npos_params.into_custom_parameter(), ))) .with_npos_consensus() .with_config_layer(|layer| { layer .write(["network", "transaction_gossip_period_ms"], 200_i64) .write(["network", "transaction_gossip_public_target_cap"], 3_i64) .write( ["network", "transaction_gossip_restricted_target_cap"], 3_i64, ) .write( ["network", "transaction_gossip_restricted_fallback"], "public_overlay", ) .write( ["network", "transaction_gossip_restricted_public_payload"], "forward", ) .write(["network", "p2p_post_queue_cap"], 8192_i64) .write(["network", "p2p_queue_cap_high"], 16384_i64) .write(["network", "p2p_queue_cap_low"], 65536_i64) .write(["network", "disconnect_on_post_overflow"], false) // Keep the generated-load run focused on consensus/network stability. The`

## IROHA_TEST_DUMP_GENESIS (test: 1)

- test: crates/iroha_test_network/src/lib.rs:14485 — `if let Ok(dump_path) = env::var("IROHA_TEST_DUMP_GENESIS") {`

## IROHA_TEST_NETWORK_PARALLELISM (test: 1)

- test: integration_tests/tests/address_canonicalisation.rs:42 — `if let Ok(raw) = env::var("IROHA_TEST_NETWORK_PARALLELISM")`

## IROHA_TEST_PREBUILD_DEFAULT_EXECUTOR (build: 1, test: 1)

- test: crates/iroha_test_network/src/config.rs:486 — `if std::env::var("IROHA_TEST_PREBUILD_DEFAULT_EXECUTOR")`
- build: integration_tests/build.rs:76 — `if env::var("IROHA_TEST_PREBUILD_DEFAULT_EXECUTOR")`

## IROHA_TEST_SERIALIZE_NETWORKS (test: 2)

- test: integration_tests/tests/address_canonicalisation.rs:37 — `if let Ok(raw) = env::var("IROHA_TEST_SERIALIZE_NETWORKS")`
- test: integration_tests/tests/asset.rs:270 — `if std::env::var_os("IROHA_TEST_SERIALIZE_NETWORKS").is_none() {`

## IROHA_TEST_SKIP_BUILD (test: 1)

- test: integration_tests/src/binary_resolver.rs:51 — `std::env::var("IROHA_TEST_SKIP_BUILD").ok().as_deref(),`

## IROHA_TEST_USE_DEFAULT_EXECUTOR (prod: 1, test: 1)

- test: crates/iroha_core/src/executor.rs:18997 — `std::env::var_os("IROHA_TEST_USE_DEFAULT_EXECUTOR")?;`
- prod: crates/iroha_core/src/executor_contract_dispatch_tests.rs:277 — `std::env::var_os("IROHA_TEST_USE_DEFAULT_EXECUTOR")?;`

## IROHA_THROUGHPUT_ARTIFACT_DIR (test: 3)

- test: integration_tests/tests/sumeragi_localnet_smoke.rs:3780 — `if let Some(artifact_root) = std::env::var_os("IROHA_THROUGHPUT_ARTIFACT_DIR") {`
- test: integration_tests/tests/sumeragi_localnet_smoke.rs:3859 — `.write( ["torii", "preauth_allow_cidrs"], TomlValue::Array(vec![ TomlValue::String("127.0.0.0/8".into()), TomlValue::String("::1/128".into()), ]), ) .write( ["torii", "api_rate_limit_bypass_cidrs"], TomlValue::Array(vec![ TomlValue::String("127.0.0.0/8".into()), TomlValue::String("::1/128".into()), ]), ) .write(["torii", "preauth_rate_per_ip_per_sec"], 1_000_000_i64) .write(["torii", "preauth_burst_per_ip"], 2_000_000_i64) .write(["torii", "query_rate_per_authority_per_sec"], 0_i64) .write(["torii", "query_burst_per_authority"], 0_i64) .write(["torii", "tx_rate_per_authority_per_sec"], 0_i64) .write(["torii", "tx_burst_per_authority"], 0_i64) .write(["torii", "api_high_load_tx_threshold"], 262_144_i64); if throughput_rbc_encoding_for_config == "rs16" { let _ = layer .write( ["sumeragi", "advanced", "rbc", "data_shards"], i64::try_from(throughput_rbc_data_shards).unwrap_or(i64::MAX), ) .write( ["sumeragi", "advanced", "rbc", "parity_shards"], i64::try_from(throughput_rbc_parity_shards).unwrap_or(i64::MAX), ); } }); let result: Result<()> = async { let Some(network) = sandbox::start_network_async_or_skip( builder, stringify!(permissioned_localnet_throughput_10k_tps), ) .await? else { return Ok(()); }; let network_dir = network.env_dir().to_path_buf(); let http = HttpClient::new(); let mut artifacts = ThroughputArtifacts::default(); let run_result: Result<()> = async { wait_for_status_responses(&network, Duration::from_secs(30)).await?; let baseline_statuses = collect_statuses(&network, STATUS_POLL_TIMEOUT).await?; let baseline_non_empty = baseline_statuses .iter() .map(|status| status.blocks_non_empty) .min() .unwrap_or_default(); let baseline_approved = baseline_statuses .iter() .map(|status| status.txs_approved) .min() .unwrap_or_default(); let total_blocks_default = THROUGHPUT_WARMUP_BLOCKS.saturating_add(THROUGHPUT_STEADY_BLOCKS); let total_blocks = env_or_default("IROHA_THROUGHPUT_TARGET_BLOCKS", total_blocks_default).max(1); let warmup_blocks = env_or_default( "IROHA_THROUGHPUT_WARMUP_BLOCKS", THROUGHPUT_WARMUP_BLOCKS, ) .min(total_blocks.saturating_sub(1).max(1)); let steady_blocks_default = total_blocks.saturating_sub(warmup_blocks).max(1); let steady_blocks = env_or_default( "IROHA_THROUGHPUT_STEADY_BLOCKS", steady_blocks_default, ) .max(1); let total_blocks = warmup_blocks.saturating_add(steady_blocks); let submit_batch = env_or_default("IROHA_THROUGHPUT_SUBMIT_BATCH", THROUGHPUT_SUBMIT_BATCH).max(1); let submit_parallelism = env_or_default("IROHA_THROUGHPUT_PARALLELISM", THROUGHPUT_SUBMIT_PARALLELISM) .max(1) .min(submit_batch); let submit_parallelism = usize::try_from(submit_parallelism) .wrap_err("submit parallelism exceeds host limits")?; let queue_soft_limit = env_or_default( "IROHA_THROUGHPUT_QUEUE_SOFT_LIMIT", THROUGHPUT_QUEUE_SOFT_LIMIT, ); let payload_bytes = env_or_default_usize( "IROHA_THROUGHPUT_PAYLOAD_BYTES", THROUGHPUT_PAYLOAD_BYTES, ) .max(32); let rng_seed = env_or_default("IROHA_THROUGHPUT_RNG_SEED", THROUGHPUT_RNG_SEED); let warmup_target_height = baseline_non_empty.saturating_add(warmup_blocks); let steady_target_height = warmup_target_height.saturating_add(steady_blocks); let warmup_txs = warmup_blocks.saturating_mul(THROUGHPUT_BLOCK_MAX_TXS); let steady_txs = steady_blocks.saturating_mul(THROUGHPUT_BLOCK_MAX_TXS); let total_txs = warmup_txs.saturating_add(steady_txs); artifacts.recipe = Some(ThroughputArtifactRecipe { peers: network.peers().len() as u64, block_time_ms: THROUGHPUT_BLOCK_TIME_MS, commit_time_ms: THROUGHPUT_COMMIT_TIME_MS, block_max_txs: THROUGHPUT_BLOCK_MAX_TXS, warmup_blocks, steady_blocks, total_blocks, warmup_txs, steady_txs, total_txs, submit_batch, submit_parallelism: submit_parallelism as u64, queue_soft_limit, payload_bytes: payload_bytes as u64, load_kind: "log".to_owned(), transfer_accounts: 0, transfer_initial_balance: 0, transfer_max_amount: 0, ram_lfe_email_accounts: 0, ram_lfe_email_policy: String::new(), ram_lfe_program: String::new(), rng_seed, snapshot_mode: "disabled".to_owned(), snapshot_create_every_ms: 0, rbc_encoding: throughput_rbc_encoding.clone(), rbc_data_shards: throughput_rbc_data_shards, rbc_parity_shards: throughput_rbc_parity_shards, }); let slo_p95_ms = env_or_default("IROHA_THROUGHPUT_SLO_P95_MS", THROUGHPUT_SLO_P95_MS); let slo_p99_ms = env_or_default("IROHA_THROUGHPUT_SLO_P99_MS", THROUGHPUT_SLO_P99_MS); let slo_view_change_rate = env_or_default_f64( "IROHA_THROUGHPUT_SLO_VIEW_CHANGE_RATE", THROUGHPUT_SLO_VIEW_CHANGE_RATE_MAX, ); let slo_backpressure_rate = env_or_default_f64( "IROHA_THROUGHPUT_SLO_BACKPRESSURE_RATE", THROUGHPUT_SLO_BACKPRESSURE_RATE_MAX, ); let slo_queue_saturation = env_or_default_f64( "IROHA_THROUGHPUT_SLO_QUEUE_SAT_FRAC", THROUGHPUT_SLO_QUEUE_SAT_FRAC_MAX, ); artifacts.slo = Some(ThroughputArtifactSlo { commit_p95_ms: slo_p95_ms, commit_p99_ms: slo_p99_ms, view_change_rate_max: slo_view_change_rate, backpressure_rate_max: slo_backpressure_rate, queue_saturation_max: slo_queue_saturation, }); let submit_clients: Vec<_> = network.peers().iter().map(|peer| peer.client()).collect(); ensure!( !submit_clients.is_empty(), "network must have at least one peer" ); eprintln!( "localnet throughput recipe: peers={}, block_time_ms={}, commit_time_ms={}, block_max_txs={}, warmup_blocks={}, steady_blocks={}, total_blocks={}, payload_bytes={}, submit_batch={}, submit_parallelism={}, queue_soft_limit={}, rng_seed={}, rbc_encoding={}, rbc_data_shards={}, rbc_parity_shards={}, baseline_non_empty={}, baseline_approved={}", network.peers().len(), THROUGHPUT_BLOCK_TIME_MS, THROUGHPUT_COMMIT_TIME_MS, THROUGHPUT_BLOCK_MAX_TXS, warmup_blocks, steady_blocks, total_blocks, payload_bytes, submit_batch, submit_parallelism, queue_soft_limit, rng_seed, throughput_rbc_encoding, throughput_rbc_data_shards, throughput_rbc_parity_shards, baseline_non_empty, baseline_approved, ); let warmup_submit_elapsed = submit_logs( 0, warmup_txs, &network, &submit_clients, submit_batch, submit_parallelism, queue_soft_limit, payload_bytes, rng_seed, ) .await?; let mut last_progress = Instant::now(); let mut last_min_non_empty = baseline_non_empty; let mut last_log = Instant::now() .checked_sub(THROUGHPUT_PROGRESS_LOG_INTERVAL) .unwrap_or_else(Instant::now); let mut last_snapshot: Vec<StatusSnapshot> = Vec::new(); loop { if let Ok(statuses) = collect_statuses(&network, SOAK_STATUS_POLL_TIMEOUT).await { let min_non_empty = statuses .iter() .map(|status| status.blocks_non_empty) .min() .unwrap_or_default(); let max_non_empty = statuses .iter() .map(|status| status.blocks_non_empty) .max() .unwrap_or_default(); if min_non_empty > last_min_non_empty { last_min_non_empty = min_non_empty; last_progress = Instant::now(); } last_snapshot = statuses .iter() .map(StatusSnapshot::from_status) .collect(); if last_log.elapsed() >= THROUGHPUT_PROGRESS_LOG_INTERVAL { eprintln!( "localnet throughput warmup progress (target_non_empty={warmup_target_height}, min_non_empty={min_non_empty}, max_non_empty={max_non_empty}): {last_snapshot:?}" ); last_log = Instant::now(); } if statuses .iter() .all(|status| status.blocks_non_empty >= warmup_target_height) { break; } } if last_progress.elapsed() >= THROUGHPUT_STALL_THRESHOLD { return Err(eyre!( "localnet throughput warmup stalled for {:?} (min_non_empty={last_min_non_empty}, target_non_empty={warmup_target_height}): last_snapshot={last_snapshot:?}", THROUGHPUT_STALL_THRESHOLD )); } sleep(SOAK_STATUS_POLL_INTERVAL).await; } let warmup_metrics = collect_metrics_snapshots(&network, &http, THROUGHPUT_METRICS_TIMEOUT).await?; let steady_start_statuses = collect_statuses(&network, SOAK_STATUS_POLL_TIMEOUT).await?; let steady_start_approved = steady_start_statuses .iter() .map(|status| status.txs_approved) .min() .unwrap_or(baseline_approved); let steady_start = Instant::now(); let steady_submit_elapsed = submit_logs( warmup_txs, steady_txs, &network, &submit_clients, submit_batch, submit_parallelism, queue_soft_limit, payload_bytes, rng_seed, ) .await?; let mut samples: Vec<ThroughputSample> = Vec::new(); let mut last_progress = Instant::now(); let mut last_min_non_empty = warmup_target_height; let mut last_log = Instant::now() .checked_sub(THROUGHPUT_PROGRESS_LOG_INTERVAL) .unwrap_or_else(Instant::now); let mut last_snapshot: Vec<StatusSnapshot> = Vec::new(); loop { if let Ok(statuses) = collect_statuses(&network, SOAK_STATUS_POLL_TIMEOUT).await { let sumeragi_statuses = collect_sumeragi_statuses(&network, SOAK_STATUS_POLL_TIMEOUT).await?; let min_non_empty = statuses .iter() .map(|status| status.blocks_non_empty) .min() .unwrap_or_default(); let max_non_empty = statuses .iter() .map(|status| status.blocks_non_empty) .max() .unwrap_or_default(); if min_non_empty > last_min_non_empty { last_min_non_empty = min_non_empty; last_progress = Instant::now(); } let status_snapshots: Vec<StatusSnapshot> = statuses .iter() .map(StatusSnapshot::from_status) .collect(); let sumeragi_snapshots: Vec<SumeragiStatusSnapshot> = sumeragi_statuses .iter() .map(SumeragiStatusSnapshot::from_status) .collect(); let timestamp_ms = SystemTime::now() .duration_since(UNIX_EPOCH) .unwrap_or_default() .as_millis(); samples.push(ThroughputSample { phase: None, timestamp_ms: u64::try_from(timestamp_ms).unwrap_or(u64::MAX), statuses: status_snapshots.clone(), sumeragi: sumeragi_snapshots, }); last_snapshot = status_snapshots; if last_log.elapsed() >= THROUGHPUT_PROGRESS_LOG_INTERVAL { eprintln!( "localnet throughput steady progress (target_non_empty={steady_target_height}, min_non_empty={min_non_empty}, max_non_empty={max_non_empty}): {last_snapshot:?}" ); last_log = Instant::now(); } if statuses .iter() .all(|status| status.blocks_non_empty >= steady_target_height) { break; } } if last_progress.elapsed() >= THROUGHPUT_STALL_THRESHOLD { return Err(eyre!( "localnet throughput stalled for {:?} (min_non_empty={last_min_non_empty}, target_non_empty={steady_target_height}): last_snapshot={last_snapshot:?}", THROUGHPUT_STALL_THRESHOLD )); } sleep(THROUGHPUT_SAMPLE_INTERVAL).await; } let steady_elapsed = steady_start.elapsed(); let after_statuses = collect_statuses(&network, SOAK_STATUS_POLL_TIMEOUT).await?; let after_metrics = collect_metrics_snapshots(&network, &http, THROUGHPUT_METRICS_TIMEOUT).await?; ensure!( after_statuses .iter() .all(|status| status.blocks_non_empty >= steady_target_height), "not all peers reached target non-empty height {steady_target_height}: {after_statuses:?}" ); let max_commit_time_ms = after_statuses .iter() .map(|status| status.commit_time_ms) .max() .unwrap_or_default(); let max_commit_time_allowed = THROUGHPUT_COMMIT_TIME_MS .saturating_mul(THROUGHPUT_COMMIT_TIME_MAX_MULTIPLIER); let mut min_commit_time_ms = u64::MAX; let mut sum_commit_time_ms = 0_u128; for status in &after_statuses { let value = status.commit_time_ms; min_commit_time_ms = min_commit_time_ms.min(value); sum_commit_time_ms = sum_commit_time_ms.saturating_add(u128::from(value)); } let avg_commit_time_ms = if after_statuses.is_empty() { 0_u64 } else { (sum_commit_time_ms / u128::from(after_statuses.len() as u64)) as u64 }; let min_commit_time_ms = if min_commit_time_ms == u64::MAX { 0_u64 } else { min_commit_time_ms }; let (commit_p95_ms, commit_p99_ms, commit_hist_count) = commit_time_quantiles(&warmup_metrics, &after_metrics); let commit_p95_ms = commit_p95_ms.unwrap_or_default(); let commit_p99_ms = commit_p99_ms.unwrap_or_default(); let committed_approved = after_statuses .iter() .map(|status| status.txs_approved) .min() .unwrap_or(steady_start_approved) .saturating_sub(steady_start_approved); let committed_tps = if steady_elapsed.as_secs_f64() > 0.0 { committed_approved as f64 / steady_elapsed.as_secs_f64() } else { 0.0 }; let submitted_tps = if steady_submit_elapsed.as_secs_f64() > 0.0 { steady_txs as f64 / steady_submit_elapsed.as_secs_f64() } else { 0.0 }; let (view_change_avg, view_change_max) = rate_summary( steady_start_statuses .iter() .map(|status| u64::from(status.view_changes)) .collect::<Vec<u64>>() .as_slice(), after_statuses .iter() .map(|status| u64::from(status.view_changes)) .collect::<Vec<u64>>() .as_slice(), steady_elapsed, ); let (backpressure_avg, backpressure_max) = rate_summary( warmup_metrics .iter() .map(|snapshot| { parse_prom_counter( &snapshot.payload, "sumeragi_pacemaker_backpressure_deferrals_total", ) .expect("metrics must expose pacemaker backpressure counter") }) .collect::<Vec<u64>>() .as_slice(), after_metrics .iter() .map(|snapshot| { parse_prom_counter( &snapshot.payload, "sumeragi_pacemaker_backpressure_deferrals_total", ) .expect("metrics must expose pacemaker backpressure counter") }) .collect::<Vec<u64>>() .as_slice(), steady_elapsed, ); let mut saturated_samples = 0_u64; let mut total_samples = 0_u64; let mut max_queue_depth = 0_u64; for sample in &samples { for status in &sample.sumeragi { total_samples = total_samples.saturating_add(1); if status.tx_queue_saturated { saturated_samples = saturated_samples.saturating_add(1); } max_queue_depth = max_queue_depth.max(status.tx_queue_depth); } } let queue_saturated_frac = if total_samples > 0 { saturated_samples as f64 / total_samples as f64 } else { 0.0 }; let metrics = ThroughputArtifactMetrics { submitted_tps, committed_tps, commit_p95_ms, commit_p99_ms, commit_hist_count, commit_time_ms_min: min_commit_time_ms, commit_time_ms_avg: avg_commit_time_ms, commit_time_ms_max: max_commit_time_ms, view_change_rate_avg: view_change_avg, view_change_rate_max: view_change_max, backpressure_rate_avg: backpressure_avg, backpressure_rate_max: backpressure_max, queue_saturated_frac, max_queue_depth, steady_elapsed_ms: steady_elapsed.as_millis() as u64, warmup_submit_elapsed_ms: warmup_submit_elapsed.as_millis() as u64, steady_submit_elapsed_ms: steady_submit_elapsed.as_millis() as u64, }; artifacts.metrics = Some(metrics); artifacts.samples = samples; artifacts.warmup_metrics = warmup_metrics; artifacts.after_metrics = after_metrics; eprintln!( "localnet throughput metrics: peers={}, warmup_blocks={}, steady_blocks={}, warmup_txs={}, steady_txs={}, submit_batch={}, submit_parallelism={}, queue_soft_limit={}, payload_bytes={}, warmup_submit_elapsed={:?}, steady_submit_elapsed={:?}, steady_elapsed={:?}, submitted_tps={:.2}, committed_tps={:.2}, commit_hist_count={}, commit_time_ms(min/avg/max/p95/p99)={}/{}/{}/{}/{}, view_change_rate(avg/max)={:.4}/{:.4}, backpressure_rate(avg/max)={:.4}/{:.4}, queue_saturated_frac={:.2}, max_queue_depth={}", network.peers().len(), warmup_blocks, steady_blocks, warmup_txs, steady_txs, submit_batch, submit_parallelism, queue_soft_limit, payload_bytes, warmup_submit_elapsed, steady_submit_elapsed, steady_elapsed, submitted_tps, committed_tps, commit_hist_count, min_commit_time_ms, avg_commit_time_ms, max_commit_time_ms, commit_p95_ms, commit_p99_ms, view_change_avg, view_change_max, backpressure_avg, backpressure_max, queue_saturated_frac, max_queue_depth, ); ensure!( max_commit_time_ms <= max_commit_time_allowed, "commit time exceeded target: max_commit_time_ms={max_commit_time_ms}, allowed={max_commit_time_allowed}", ); if commit_hist_count > 0 { ensure!( commit_p95_ms <= slo_p95_ms, "p95 commit time exceeded SLO: p95_ms={commit_p95_ms}, slo_p95_ms={slo_p95_ms}", ); ensure!( commit_p99_ms <= slo_p99_ms, "p99 commit time exceeded SLO: p99_ms={commit_p99_ms}, slo_p99_ms={slo_p99_ms}", ); } if slo_view_change_rate > 0.0 { ensure!( view_change_max <= slo_view_change_rate, "view change rate exceeded SLO: max_rate={view_change_max:.4}, slo_rate={slo_view_change_rate:.4}", ); } if slo_backpressure_rate > 0.0 { ensure!( backpressure_max <= slo_backpressure_rate, "backpressure deferral rate exceeded SLO: max_rate={backpressure_max:.4}, slo_rate={slo_backpressure_rate:.4}", ); } if slo_queue_saturation > 0.0 { ensure!( queue_saturated_frac <= slo_queue_saturation, "queue saturation exceeded SLO: fraction={queue_saturated_frac:.2}, slo={slo_queue_saturation:.2}", ); } Ok(()) } .await; if let Err(err) = &run_result { artifacts.error = Some(err.to_string()); } if let Some(artifact_root) = std::env::var_os("IROHA_THROUGHPUT_ARTIFACT_DIR") { let root = PathBuf::from(artifact_root); let peer_logs: Vec<PeerLogInfo> = network .peers() .iter() .enumerate() .map(|(index, peer)| PeerLogInfo { index: index as u64, mnemonic: peer.mnemonic().to_string(), stdout_log: peer .latest_stdout_log_path() .map(|path| path.to_string_lossy().to_string()), stderr_log: peer .latest_stderr_log_path() .map(|path| path.to_string_lossy().to_string()), }) .collect(); if let Err(err) = write_throughput_artifacts(&root, &network_dir, &peer_logs, &artifacts) { eprintln!("throughput artifact write failed: {err:?}"); } } network.shutdown().await; run_result } .await; if let Some(previous_ttl) = previous_ttl { set_env_var("IROHA_TEST_CLIENT_TTL_MS", previous_ttl); } else { remove_env_var("IROHA_TEST_CLIENT_TTL_MS"); } if sandbox::handle_result(result, stringify!(permissioned_localnet_throughput_10k_tps))? .is_none() { return Ok(()); } Ok(()) })`
- test: integration_tests/tests/sumeragi_localnet_smoke.rs:3872 — `.write( ["torii", "preauth_allow_cidrs"], TomlValue::Array(vec![ TomlValue::String("127.0.0.0/8".into()), TomlValue::String("::1/128".into()), ]), ) .write( ["torii", "api_rate_limit_bypass_cidrs"], TomlValue::Array(vec![ TomlValue::String("127.0.0.0/8".into()), TomlValue::String("::1/128".into()), ]), ) .write(["torii", "preauth_rate_per_ip_per_sec"], 1_000_000_i64) .write(["torii", "preauth_burst_per_ip"], 2_000_000_i64) .write(["torii", "query_rate_per_authority_per_sec"], 0_i64) .write(["torii", "query_burst_per_authority"], 0_i64) .write(["torii", "tx_rate_per_authority_per_sec"], 0_i64) .write(["torii", "tx_burst_per_authority"], 0_i64) .write(["torii", "api_high_load_tx_threshold"], 262_144_i64); }); let result: Result<()> = async { let Some(network) = sandbox::start_network_async_or_skip( builder, stringify!(npos_localnet_throughput_10k_tps), ) .await? else { return Ok(()); }; let network_dir = network.env_dir().to_path_buf(); let http = HttpClient::new(); let mut artifacts = ThroughputArtifacts::default(); let run_result: Result<()> = async { wait_for_status_responses(&network, Duration::from_secs(30)).await?; let baseline_statuses = collect_statuses(&network, STATUS_POLL_TIMEOUT).await?; let baseline_non_empty = baseline_statuses .iter() .map(|status| status.blocks_non_empty) .min() .unwrap_or_default(); let baseline_approved = baseline_statuses .iter() .map(|status| status.txs_approved) .min() .unwrap_or_default(); let total_blocks_default = THROUGHPUT_WARMUP_BLOCKS.saturating_add(THROUGHPUT_STEADY_BLOCKS); let total_blocks = env_or_default("IROHA_THROUGHPUT_TARGET_BLOCKS", total_blocks_default).max(1); let warmup_blocks = env_or_default( "IROHA_THROUGHPUT_WARMUP_BLOCKS", THROUGHPUT_WARMUP_BLOCKS, ) .min(total_blocks.saturating_sub(1).max(1)); let steady_blocks_default = total_blocks.saturating_sub(warmup_blocks).max(1); let steady_blocks = env_or_default("IROHA_THROUGHPUT_STEADY_BLOCKS", steady_blocks_default) .max(1); let total_blocks = warmup_blocks.saturating_add(steady_blocks); let submit_batch = env_or_default("IROHA_THROUGHPUT_SUBMIT_BATCH", THROUGHPUT_SUBMIT_BATCH).max(1); let submit_parallelism = env_or_default("IROHA_THROUGHPUT_PARALLELISM", THROUGHPUT_SUBMIT_PARALLELISM) .max(1) .min(submit_batch); let submit_parallelism = usize::try_from(submit_parallelism) .wrap_err("submit parallelism exceeds host limits")?; let queue_soft_limit = env_or_default( "IROHA_THROUGHPUT_QUEUE_SOFT_LIMIT", THROUGHPUT_QUEUE_SOFT_LIMIT, ); let payload_bytes = env_or_default_usize( "IROHA_THROUGHPUT_PAYLOAD_BYTES", THROUGHPUT_PAYLOAD_BYTES, ) .max(32); let rng_seed = env_or_default("IROHA_THROUGHPUT_RNG_SEED", THROUGHPUT_RNG_SEED); let warmup_target_height = baseline_non_empty.saturating_add(warmup_blocks); let steady_target_height = warmup_target_height.saturating_add(steady_blocks); let warmup_txs = warmup_blocks.saturating_mul(THROUGHPUT_BLOCK_MAX_TXS); let steady_txs = steady_blocks.saturating_mul(THROUGHPUT_BLOCK_MAX_TXS); let total_txs = warmup_txs.saturating_add(steady_txs); artifacts.recipe = Some(ThroughputArtifactRecipe { peers: network.peers().len() as u64, block_time_ms: THROUGHPUT_BLOCK_TIME_MS, commit_time_ms: THROUGHPUT_COMMIT_TIME_MS, block_max_txs: THROUGHPUT_BLOCK_MAX_TXS, warmup_blocks, steady_blocks, total_blocks, warmup_txs, steady_txs, total_txs, submit_batch, submit_parallelism: submit_parallelism as u64, queue_soft_limit, payload_bytes: payload_bytes as u64, load_kind: "log".to_owned(), transfer_accounts: 0, transfer_initial_balance: 0, transfer_max_amount: 0, ram_lfe_email_accounts: 0, ram_lfe_email_policy: String::new(), ram_lfe_program: String::new(), rng_seed, snapshot_mode: "disabled".to_owned(), snapshot_create_every_ms: 0, rbc_encoding: "plain".to_owned(), rbc_data_shards: 4, rbc_parity_shards: 2, }); let slo_p95_ms = env_or_default("IROHA_THROUGHPUT_SLO_P95_MS", THROUGHPUT_NPOS_SLO_P95_MS); let slo_p99_ms = env_or_default("IROHA_THROUGHPUT_SLO_P99_MS", THROUGHPUT_NPOS_SLO_P99_MS); let slo_view_change_rate = env_or_default_f64( "IROHA_THROUGHPUT_SLO_VIEW_CHANGE_RATE", THROUGHPUT_NPOS_SLO_VIEW_CHANGE_RATE_MAX, ); let slo_backpressure_rate = env_or_default_f64( "IROHA_THROUGHPUT_SLO_BACKPRESSURE_RATE", THROUGHPUT_NPOS_SLO_BACKPRESSURE_RATE_MAX, ); let slo_queue_saturation = env_or_default_f64( "IROHA_THROUGHPUT_SLO_QUEUE_SAT_FRAC", THROUGHPUT_NPOS_SLO_QUEUE_SAT_FRAC_MAX, ); artifacts.slo = Some(ThroughputArtifactSlo { commit_p95_ms: slo_p95_ms, commit_p99_ms: slo_p99_ms, view_change_rate_max: slo_view_change_rate, backpressure_rate_max: slo_backpressure_rate, queue_saturation_max: slo_queue_saturation, }); let submit_clients: Vec<_> = network.peers().iter().map(|peer| peer.client()).collect(); ensure!( !submit_clients.is_empty(), "network must have at least one peer" ); eprintln!( "localnet throughput recipe: peers={}, block_time_ms={}, commit_time_ms={}, block_max_txs={}, warmup_blocks={}, steady_blocks={}, total_blocks={}, payload_bytes={}, submit_batch={}, submit_parallelism={}, queue_soft_limit={}, rng_seed={}, baseline_non_empty={}, baseline_approved={}", network.peers().len(), THROUGHPUT_BLOCK_TIME_MS, THROUGHPUT_COMMIT_TIME_MS, THROUGHPUT_BLOCK_MAX_TXS, warmup_blocks, steady_blocks, total_blocks, payload_bytes, submit_batch, submit_parallelism, queue_soft_limit, rng_seed, baseline_non_empty, baseline_approved, ); let warmup_submit_elapsed = submit_logs( 0, warmup_txs, &network, &submit_clients, submit_batch, submit_parallelism, queue_soft_limit, payload_bytes, rng_seed, ) .await?; let mut last_progress = Instant::now(); let mut last_min_non_empty = baseline_non_empty; let mut last_log = Instant::now() .checked_sub(THROUGHPUT_PROGRESS_LOG_INTERVAL) .unwrap_or_else(Instant::now); let mut last_snapshot: Vec<StatusSnapshot> = Vec::new(); loop { if let Ok(statuses) = collect_statuses(&network, SOAK_STATUS_POLL_TIMEOUT).await { let min_non_empty = statuses .iter() .map(|status| status.blocks_non_empty) .min() .unwrap_or_default(); let max_non_empty = statuses .iter() .map(|status| status.blocks_non_empty) .max() .unwrap_or_default(); last_snapshot = statuses .iter() .map(StatusSnapshot::from_status) .collect(); if min_non_empty >= warmup_target_height { break; } if min_non_empty > last_min_non_empty { last_min_non_empty = min_non_empty; last_progress = Instant::now(); } if last_log.elapsed() >= THROUGHPUT_PROGRESS_LOG_INTERVAL { last_log = Instant::now(); eprintln!( "localnet throughput warmup progress (target_non_empty={warmup_target_height}, min_non_empty={min_non_empty}, max_non_empty={max_non_empty}): {last_snapshot:?}" ); } } if last_progress.elapsed() >= THROUGHPUT_STALL_THRESHOLD { bail!( "localnet throughput warmup stalled for {:?} (min_non_empty={last_min_non_empty}, target_non_empty={warmup_target_height}): last_snapshot={last_snapshot:?}", THROUGHPUT_STALL_THRESHOLD ); } sleep(THROUGHPUT_SAMPLE_INTERVAL).await; } let warmup_metrics = collect_metrics_snapshots(&network, &http, THROUGHPUT_METRICS_TIMEOUT).await?; let steady_start_statuses = collect_statuses(&network, STATUS_POLL_TIMEOUT).await?; let steady_submit_elapsed = submit_logs( warmup_txs, steady_txs, &network, &submit_clients, submit_batch, submit_parallelism, queue_soft_limit, payload_bytes, rng_seed, ) .await?; let steady_start = Instant::now(); let mut samples: Vec<ThroughputSample> = Vec::new(); let mut last_progress = Instant::now(); let mut last_min_non_empty = warmup_target_height; let mut last_log = Instant::now() .checked_sub(THROUGHPUT_PROGRESS_LOG_INTERVAL) .unwrap_or_else(Instant::now); let mut last_snapshot: Vec<StatusSnapshot> = Vec::new(); loop { if let Ok(statuses) = collect_statuses(&network, SOAK_STATUS_POLL_TIMEOUT).await { let min_non_empty = statuses .iter() .map(|status| status.blocks_non_empty) .min() .unwrap_or_default(); let max_non_empty = statuses .iter() .map(|status| status.blocks_non_empty) .max() .unwrap_or_default(); last_snapshot = statuses .iter() .map(StatusSnapshot::from_status) .collect(); if min_non_empty >= steady_target_height { break; } if min_non_empty > last_min_non_empty { last_min_non_empty = min_non_empty; last_progress = Instant::now(); } if last_log.elapsed() >= THROUGHPUT_PROGRESS_LOG_INTERVAL { last_log = Instant::now(); eprintln!( "localnet throughput steady progress (target_non_empty={steady_target_height}, min_non_empty={min_non_empty}, max_non_empty={max_non_empty}): {last_snapshot:?}" ); } } if last_progress.elapsed() >= THROUGHPUT_STALL_THRESHOLD { bail!( "localnet throughput stalled for {:?} (min_non_empty={last_min_non_empty}, target_non_empty={steady_target_height}): last_snapshot={last_snapshot:?}", THROUGHPUT_STALL_THRESHOLD ); } let statuses = collect_statuses(&network, STATUS_POLL_TIMEOUT).await?; let sumeragi = collect_sumeragi_statuses(&network, STATUS_POLL_TIMEOUT).await?; let status_snapshots: Vec<StatusSnapshot> = statuses.iter().map(StatusSnapshot::from_status).collect(); let sumeragi_snapshots: Vec<SumeragiStatusSnapshot> = sumeragi .iter() .map(SumeragiStatusSnapshot::from_status) .collect(); let timestamp_ms = SystemTime::now() .duration_since(UNIX_EPOCH) .unwrap_or_default() .as_millis(); samples.push(ThroughputSample { phase: None, timestamp_ms: u64::try_from(timestamp_ms).unwrap_or(u64::MAX), statuses: status_snapshots, sumeragi: sumeragi_snapshots, }); sleep(THROUGHPUT_SAMPLE_INTERVAL).await; } let steady_elapsed = steady_start.elapsed(); let after_statuses = collect_statuses(&network, STATUS_POLL_TIMEOUT).await?; let after_metrics = collect_metrics_snapshots(&network, &http, THROUGHPUT_METRICS_TIMEOUT).await?; let max_commit_time_ms = after_statuses .iter() .map(|status| status.commit_time_ms) .max() .unwrap_or_default(); let max_commit_time_allowed = THROUGHPUT_COMMIT_TIME_MS .saturating_mul(THROUGHPUT_COMMIT_TIME_MAX_MULTIPLIER); let mut min_commit_time_ms = u64::MAX; let mut sum_commit_time_ms = 0_u128; for status in &after_statuses { let value = status.commit_time_ms; min_commit_time_ms = min_commit_time_ms.min(value); sum_commit_time_ms = sum_commit_time_ms.saturating_add(u128::from(value)); } let avg_commit_time_ms = if after_statuses.is_empty() { 0_u64 } else { (sum_commit_time_ms / u128::from(after_statuses.len() as u64)) as u64 }; let min_commit_time_ms = if min_commit_time_ms == u64::MAX { 0_u64 } else { min_commit_time_ms }; let (commit_p95_ms, commit_p99_ms, commit_hist_count) = commit_time_quantiles(&warmup_metrics, &after_metrics); let commit_p95_ms = commit_p95_ms.unwrap_or_default(); let commit_p99_ms = commit_p99_ms.unwrap_or_default(); let steady_approved = after_statuses .iter() .map(|status| status.txs_approved) .min() .unwrap_or_default() .saturating_sub( steady_start_statuses .iter() .map(|status| status.txs_approved) .min() .unwrap_or_default(), ); let committed_approved = steady_approved.saturating_sub(baseline_approved); let committed_tps = if steady_elapsed.as_secs_f64() > 0.0 { committed_approved as f64 / steady_elapsed.as_secs_f64() } else { 0.0 }; let submitted_tps = if steady_submit_elapsed.as_secs_f64() > 0.0 { steady_txs as f64 / steady_submit_elapsed.as_secs_f64() } else { 0.0 }; let (view_change_avg, view_change_max) = rate_summary( steady_start_statuses .iter() .map(|status| u64::from(status.view_changes)) .collect::<Vec<u64>>() .as_slice(), after_statuses .iter() .map(|status| u64::from(status.view_changes)) .collect::<Vec<u64>>() .as_slice(), steady_elapsed, ); let (backpressure_avg, backpressure_max) = rate_summary( warmup_metrics .iter() .map(|snapshot| { parse_prom_counter( &snapshot.payload, "sumeragi_pacemaker_backpressure_deferrals_total", ) .expect("metrics must expose pacemaker backpressure counter") }) .collect::<Vec<u64>>() .as_slice(), after_metrics .iter() .map(|snapshot| { parse_prom_counter( &snapshot.payload, "sumeragi_pacemaker_backpressure_deferrals_total", ) .expect("metrics must expose pacemaker backpressure counter") }) .collect::<Vec<u64>>() .as_slice(), steady_elapsed, ); let mut saturated_samples = 0_u64; let mut total_samples = 0_u64; let mut max_queue_depth = 0_u64; for sample in &samples { for status in &sample.sumeragi { total_samples = total_samples.saturating_add(1); if status.tx_queue_saturated { saturated_samples = saturated_samples.saturating_add(1); } max_queue_depth = max_queue_depth.max(status.tx_queue_depth); } } let queue_saturated_frac = if total_samples > 0 { saturated_samples as f64 / total_samples as f64 } else { 0.0 }; let metrics = ThroughputArtifactMetrics { submitted_tps, committed_tps, commit_p95_ms, commit_p99_ms, commit_hist_count, commit_time_ms_min: min_commit_time_ms, commit_time_ms_avg: avg_commit_time_ms, commit_time_ms_max: max_commit_time_ms, view_change_rate_avg: view_change_avg, view_change_rate_max: view_change_max, backpressure_rate_avg: backpressure_avg, backpressure_rate_max: backpressure_max, queue_saturated_frac, max_queue_depth, steady_elapsed_ms: steady_elapsed.as_millis() as u64, warmup_submit_elapsed_ms: warmup_submit_elapsed.as_millis() as u64, steady_submit_elapsed_ms: steady_submit_elapsed.as_millis() as u64, }; artifacts.metrics = Some(metrics); artifacts.samples = samples; artifacts.warmup_metrics = warmup_metrics; artifacts.after_metrics = after_metrics; eprintln!( "localnet throughput metrics: peers={}, warmup_blocks={}, steady_blocks={}, warmup_txs={}, steady_txs={}, submit_batch={}, submit_parallelism={}, queue_soft_limit={}, payload_bytes={}, warmup_submit_elapsed={:?}, steady_submit_elapsed={:?}, steady_elapsed={:?}, submitted_tps={:.2}, committed_tps={:.2}, commit_hist_count={}, commit_time_ms(min/avg/max/p95/p99)={}/{}/{}/{}/{}, view_change_rate(avg/max)={:.4}/{:.4}, backpressure_rate(avg/max)={:.4}/{:.4}, queue_saturated_frac={:.2}, max_queue_depth={}", network.peers().len(), warmup_blocks, steady_blocks, warmup_txs, steady_txs, submit_batch, submit_parallelism, queue_soft_limit, payload_bytes, warmup_submit_elapsed, steady_submit_elapsed, steady_elapsed, submitted_tps, committed_tps, commit_hist_count, min_commit_time_ms, avg_commit_time_ms, max_commit_time_ms, commit_p95_ms, commit_p99_ms, view_change_avg, view_change_max, backpressure_avg, backpressure_max, queue_saturated_frac, max_queue_depth, ); ensure!( max_commit_time_ms <= max_commit_time_allowed, "commit time exceeded target: max_commit_time_ms={max_commit_time_ms}, allowed={max_commit_time_allowed}", ); if commit_hist_count > 0 { ensure!( commit_p95_ms <= slo_p95_ms, "p95 commit time exceeded SLO: p95_ms={commit_p95_ms}, slo_p95_ms={slo_p95_ms}", ); ensure!( commit_p99_ms <= slo_p99_ms, "p99 commit time exceeded SLO: p99_ms={commit_p99_ms}, slo_p99_ms={slo_p99_ms}", ); } if slo_view_change_rate > 0.0 { ensure!( view_change_max <= slo_view_change_rate, "view change rate exceeded SLO: max_rate={view_change_max:.4}, slo_rate={slo_view_change_rate:.4}", ); } if slo_backpressure_rate > 0.0 { ensure!( backpressure_max <= slo_backpressure_rate, "backpressure deferral rate exceeded SLO: max_rate={backpressure_max:.4}, slo_rate={slo_backpressure_rate:.4}", ); } if slo_queue_saturation > 0.0 { ensure!( queue_saturated_frac <= slo_queue_saturation, "queue saturation exceeded SLO: fraction={queue_saturated_frac:.2}, slo={slo_queue_saturation:.2}", ); } Ok(()) } .await; if let Err(err) = &run_result { artifacts.error = Some(err.to_string()); } if let Some(artifact_root) = std::env::var_os("IROHA_THROUGHPUT_ARTIFACT_DIR") { let root = PathBuf::from(artifact_root); let peer_logs: Vec<PeerLogInfo> = network .peers() .iter() .enumerate() .map(|(index, peer)| PeerLogInfo { index: index as u64, mnemonic: peer.mnemonic().to_string(), stdout_log: peer .latest_stdout_log_path() .map(|path| path.to_string_lossy().to_string()), stderr_log: peer .latest_stderr_log_path() .map(|path| path.to_string_lossy().to_string()), }) .collect(); if let Err(err) = write_throughput_artifacts(&root, &network_dir, &peer_logs, &artifacts) { eprintln!("throughput artifact write failed: {err:?}"); } } network.shutdown().await; run_result } .await; if let Some(previous_ttl) = previous_ttl { set_env_var("IROHA_TEST_CLIENT_TTL_MS", previous_ttl); } else { remove_env_var("IROHA_TEST_CLIENT_TTL_MS"); } if sandbox::handle_result(result, stringify!(npos_localnet_throughput_10k_tps))?.is_none() { return Ok(()); } Ok(()) })`

## IROHA_THROUGHPUT_DELAY_MS (test: 1)

- test: integration_tests/tests/sumeragi_localnet_smoke.rs:571 — `if let Ok(delay) = std::env::var("IROHA_THROUGHPUT_DELAY_MS") {`

## IROHA_THROUGHPUT_RBC_ENCODING (test: 1)

- test: integration_tests/tests/sumeragi_localnet_smoke.rs:3854 — `sumeragi_localnet_external_case_body!("permissioned_localnet_throughput_10k_tps", "integration_tests/tests/sumeragi_localnet_smoke.rs", "9e77807dddcf6ad9c059a4771045d822e33bf692e19609379ff6cb993f7014dd", "f429f5f6e4916c8dd0181b37ebfa15ee68d907c1a9d814277d9566d4eb6481d5", "66ad97553474d17c4fd49a318a43a246c503241429451ec1c25c3a242ff60109", "33b8e2cd32d431cd0a873d8c75998766006c01aa5bd91f6dcb45b9b321474ad7", 13 => { init_instruction_registry(); let _guard = LOCALNET_SMOKE_GUARD .get_or_init(|| Mutex::new(())) .lock() .await; let previous_ttl = std::env::var_os("IROHA_TEST_CLIENT_TTL_MS"); set_env_var( "IROHA_TEST_CLIENT_TTL_MS", THROUGHPUT_CLIENT_TTL.as_millis().to_string(), ); let throughput_rbc_encoding = std::env::var("IROHA_THROUGHPUT_RBC_ENCODING").unwrap_or_else(|_| "plain".to_owned()); let throughput_rbc_data_shards = env_or_default("IROHA_THROUGHPUT_RBC_DATA_SHARDS", 4); let throughput_rbc_parity_shards = env_or_default("IROHA_THROUGHPUT_RBC_PARITY_SHARDS", 2); let throughput_rbc_encoding_for_config = throughput_rbc_encoding.clone(); let builder = NetworkBuilder::new() .with_peers(7) .with_auto_populated_trusted_peers() .with_real_genesis_keypair() .with_block_cadence(THROUGHPUT_PIPELINE_TIME) .with_genesis_instruction(SetParameter::new(Parameter::Block( BlockParameter::MaxTransactions(nonzero!(THROUGHPUT_BLOCK_MAX_TXS)), ))) .with_permissioned_consensus() .with_config_layer(move |layer| { let layer = layer .write( ["sumeragi", "advanced", "rbc", "encoding"], throughput_rbc_encoding_for_config.as_str(), ) .write(["network", "transaction_gossip_period_ms"], 200_i64) .write(["network", "transaction_gossip_public_target_cap"], 3_i64) .write( ["network", "transaction_gossip_restricted_target_cap"], 3_i64, ) .write( ["network", "transaction_gossip_restricted_fallback"], "public_overlay", ) .write( ["network", "transaction_gossip_restricted_public_payload"], "forward", ) .write(["network", "p2p_post_queue_cap"], 8192_i64) .write(["network", "p2p_queue_cap_high"], 16384_i64) .write(["network", "p2p_queue_cap_low"], 65536_i64) .write(["network", "disconnect_on_post_overflow"], false) // Keep the generated-load run focused on consensus/network stability. The`

## IROHA_TORII_ALLOW_LIVE_ASSET_HOLDER_AGGREGATE (test: 1)

- test: crates/iroha_torii/src/routing.rs:54957 — `|| std::env::var("IROHA_TORII_ALLOW_LIVE_ASSET_HOLDER_AGGREGATE")`

## IROHA_TORII_LOCAL_READ_FANOUT_COORDINATOR (prod: 1)

- prod: crates/iroha_torii/src/lib.rs:2389 — `std::env::var("IROHA_TORII_LOCAL_READ_FANOUT_COORDINATOR")`

## IROHA_TORII_OPENAPI_ACTUAL (test: 1)

- test: crates/iroha_torii/tests/router_feature_matrix.rs:83 — `if let Ok(actual_path) = std::env::var("IROHA_TORII_OPENAPI_ACTUAL") {`

## IROHA_TORII_OPENAPI_EXPECTED (test: 2)

- test: crates/iroha_torii/tests/router_feature_matrix.rs:77 — `std::env::var("IROHA_TORII_OPENAPI_EXPECTED").is_err(),`
- test: crates/iroha_torii/tests/router_feature_matrix.rs:93 — `let Ok(expected_path) = std::env::var("IROHA_TORII_OPENAPI_EXPECTED") else {`

## IROHA_TORII_OPENAPI_TOKENS (tool: 2)

- tool: xtask/src/main.rs:13875 — `if let Some(env_tokens) = std::env::var_os("IROHA_TORII_OPENAPI_TOKENS") {`
- tool: xtask/src/main.rs:13923 — `token_header = std::env::var("IROHA_TORII_OPENAPI_TOKENS")`

## IROHA_TORII_PUBLIC_DATASPACE_UPSTREAMS (prod: 1)

- prod: crates/iroha_torii/src/lib.rs:2348 — `let Ok(raw) = std::env::var("IROHA_TORII_PUBLIC_DATASPACE_UPSTREAMS") else {`

## IROHA_TORII_URL (prod: 1)

- prod: mochi/mochi-core/src/bootstrap.rs:262 — `torii_url: std::env::var("IROHA_TORII_URL")`

## IVM_COMPILER_DEBUG (test: 1)

- test: crates/kotodama_lang/src/compiler.rs:17262 — `if cfg!(any(test, debug_assertions)) && std::env::var_os("IVM_COMPILER_DEBUG").is_some() {`

## IVM_CUDA_GENCODE (build: 1)

- build: crates/ivm/build.rs:302 — `env::var("IVM_CUDA_GENCODE").unwrap_or_else(|_| DEFAULT_CUDA_GENCODE.to_string());`

## IVM_CUDA_NVCC (build: 1)

- build: crates/ivm/build.rs:296 — `let executable = env::var("IVM_CUDA_NVCC")`

## IVM_CUDA_NVCC_EXTRA (build: 1)

- build: crates/ivm/build.rs:303 — `let extra_flags = env::var("IVM_CUDA_NVCC_EXTRA")`

## IVM_CUDA_PTX_MODE (build: 1)

- build: crates/ivm/build.rs:269 — `match env::var("IVM_CUDA_PTX_MODE") {`

## IVM_CUDA_SELFTEST_TRACE (prod: 1)

- prod: crates/ivm/src/cuda.rs:115 — `if std::env::var_os("IVM_CUDA_SELFTEST_TRACE").is_some() {`

## IVM_DEBUG_AED_ASSET_DEFINITION (test: 1)

- test: crates/iroha_core/tests/ivm_pointer_abi_apply.rs:379 — `let aed_asset_raw = std::env::var("IVM_DEBUG_AED_ASSET_DEFINITION").unwrap_or_else(|_| {`

## IVM_DEBUG_ASSET_DEFINITION (test: 1)

- test: crates/iroha_core/tests/ivm_pointer_abi_apply.rs:244 — `let asset_raw = std::env::var("IVM_DEBUG_ASSET_DEFINITION")`

## IVM_DEBUG_CBDC_ASSET_DEFINITION (test: 1)

- test: crates/iroha_core/tests/ivm_pointer_abi_apply.rs:385 — `let cbdc_asset_raw = std::env::var("IVM_DEBUG_CBDC_ASSET_DEFINITION").unwrap_or_else(|_| {`

## IVM_DEBUG_DOMAIN (test: 2)

- test: crates/iroha_core/tests/ivm_pointer_abi_apply.rs:246 — `let domain_raw = std::env::var("IVM_DEBUG_DOMAIN").unwrap_or_else(|_| "centralbank".to_owned());`
- test: crates/iroha_core/tests/ivm_pointer_abi_apply.rs:392 — `std::env::var("IVM_DEBUG_DOMAIN").unwrap_or_else(|_| "centralbank.universal".to_owned());`

## IVM_DEBUG_FROM_ACCOUNT (test: 2)

- test: crates/iroha_core/tests/ivm_pointer_abi_apply.rs:242 — `std::env::var("IVM_DEBUG_FROM_ACCOUNT").expect("IVM_DEBUG_FROM_ACCOUNT must be set");`
- test: crates/iroha_core/tests/ivm_pointer_abi_apply.rs:377 — `std::env::var("IVM_DEBUG_FROM_ACCOUNT").expect("IVM_DEBUG_FROM_ACCOUNT must be set");`

## IVM_DEBUG_METAL_ENUM (debug: 1)

- debug: crates/ivm/src/vector.rs:475 — `std::env::var("IVM_DEBUG_METAL_ENUM")`

## IVM_DEBUG_METAL_SELFTEST (debug: 1)

- debug: crates/ivm/src/vector.rs:894 — `std::env::var("IVM_DEBUG_METAL_SELFTEST")`

## IVM_DEBUG_RATIO (test: 1)

- test: crates/iroha_core/tests/ivm_pointer_abi_apply.rs:393 — `let ratio_raw = std::env::var("IVM_DEBUG_RATIO").unwrap_or_else(|_| "76".to_owned());`

## IVM_DEBUG_TO_ACCOUNT (test: 2)

- test: crates/iroha_core/tests/ivm_pointer_abi_apply.rs:243 — `let to_raw = std::env::var("IVM_DEBUG_TO_ACCOUNT").expect("IVM_DEBUG_TO_ACCOUNT must be set");`
- test: crates/iroha_core/tests/ivm_pointer_abi_apply.rs:378 — `let dst_raw = std::env::var("IVM_DEBUG_TO_ACCOUNT").expect("IVM_DEBUG_TO_ACCOUNT must be set");`

## IVM_DISABLE_CUDA (debug: 1, test: 2)

- debug: crates/ivm/src/cuda.rs:880 — `&& std::env::var("IVM_DISABLE_CUDA")`
- test: crates/ivm/tests/cuda_disable_on_mismatch.rs:47 — `original_disable_cuda: std::env::var("IVM_DISABLE_CUDA").ok(),`
- test: crates/ivm/tests/cuda_env.rs:30 — `original_disable_cuda: std::env::var("IVM_DISABLE_CUDA").ok(),`

## IVM_DISABLE_METAL (debug: 1)

- debug: crates/ivm/src/vector.rs:301 — `let disabled = std::env::var("IVM_DISABLE_METAL")`

## IVM_FORCE_CUDA_SELFTEST_FAIL (debug: 1, test: 2)

- debug: crates/ivm/src/cuda.rs:891 — `&& std::env::var("IVM_FORCE_CUDA_SELFTEST_FAIL")`
- test: crates/ivm/tests/cuda_disable_on_mismatch.rs:46 — `original_force_fail: std::env::var("IVM_FORCE_CUDA_SELFTEST_FAIL").ok(),`
- test: crates/ivm/tests/cuda_env.rs:31 — `original_force_selftest_fail: std::env::var("IVM_FORCE_CUDA_SELFTEST_FAIL").ok(),`

## IVM_FORCE_METAL_ENUM (debug: 1)

- debug: crates/ivm/src/vector.rs:447 — `std::env::var("IVM_FORCE_METAL_ENUM")`

## IVM_FORCE_METAL_SELFTEST_FAIL (debug: 1)

- debug: crates/ivm/src/vector.rs:881 — `std::env::var("IVM_FORCE_METAL_SELFTEST_FAIL")`

## IVM_TOOL_BIN (test: 1)

- test: integration_tests/tests/kotodama_examples.rs:125 — `let ivm_tool = env::var("IVM_TOOL_BIN")`

## IZANAMI_ALLOW_NET (test: 1)

- test: crates/izanami/src/chaos.rs:7808 — `std::env::var("IZANAMI_ALLOW_NET")`

## IZANAMI_TUI_ALLOW_ZERO_SEED (prod: 1)

- prod: crates/izanami/src/tui.rs:188 — `if args.seed == Some(0) && std::env::var("IZANAMI_TUI_ALLOW_ZERO_SEED").is_err() {`

## JSONSTAGE1_CUDA_ARCH (build: 1)

- build: crates/norito/accelerators/jsonstage1_cuda/build.rs:52 — `if let Some(arch_flag) = env::var_os("JSONSTAGE1_CUDA_ARCH") {`

## JSONSTAGE1_CUDA_REQUIRE (prod: 1, test: 2)

- test: crates/norito/accelerators/jsonstage1_cuda/src/lib.rs:421 — `std::env::var_os("JSONSTAGE1_CUDA_REQUIRE").is_some()`
- prod: crates/norito/src/core/sequence_plan_helper_tests.rs:60 — `if std::env::var_os("JSONSTAGE1_CUDA_REQUIRE").is_some() {`
- test: crates/norito/src/lib.rs:6303 — `if std::env::var_os("JSONSTAGE1_CUDA_REQUIRE").is_some() {`

## JSONSTAGE1_CUDA_SKIP_BUILD (build: 1)

- build: crates/norito/accelerators/jsonstage1_cuda/build.rs:23 — `if env::var_os("JSONSTAGE1_CUDA_SKIP_BUILD").is_some() {`

## KAGEMUSHA_BUILD_REVIEWED_SOURCE_CLOSURE (build: 1, prod: 1)

- build: crates/iroha_core/build.rs:37 — `env::var("KAGEMUSHA_BUILD_REVIEWED_SOURCE_CLOSURE").unwrap_or_else(|_| {`
- prod: crates/iroha_core/src/bin/kagemusha_recursive_spend_v4_bundle.rs:221 — `option_env!("KAGEMUSHA_BUILD_REVIEWED_SOURCE_CLOSURE");`

## KAGEMUSHA_BUILD_REVIEWED_SOURCE_CLOSURE_SHA256 (prod: 2)

- prod: crates/iroha_core/src/bin/kagemusha_recursive_spend_v4_bundle.rs:223 — `option_env!("KAGEMUSHA_BUILD_REVIEWED_SOURCE_CLOSURE_SHA256");`
- prod: crates/iroha_core/src/smartcontracts/isi/offline/kagemusha_terminal_registry_v4.rs:1746 — `option_env!("KAGEMUSHA_BUILD_REVIEWED_SOURCE_CLOSURE_SHA256").unwrap_or("unknown"),`

## KAGEMUSHA_BUILD_SOURCE_COMMIT (prod: 2)

- prod: crates/iroha_core/src/bin/kagemusha_recursive_spend_v4_bundle.rs:218 — `const BUILD_SOURCE_COMMIT: Option<&str> = option_env!("KAGEMUSHA_BUILD_SOURCE_COMMIT");`
- prod: crates/iroha_core/src/smartcontracts/isi/offline/kagemusha_terminal_registry_v4.rs:1744 — `option_env!("KAGEMUSHA_BUILD_SOURCE_COMMIT").unwrap_or("unknown"),`

## KAGEMUSHA_BUILD_SOURCE_TREE_SHA256 (prod: 2)

- prod: crates/iroha_core/src/bin/kagemusha_recursive_spend_v4_bundle.rs:219 — `const BUILD_SOURCE_TREE_SHA256: Option<&str> = option_env!("KAGEMUSHA_BUILD_SOURCE_TREE_SHA256");`
- prod: crates/iroha_core/src/smartcontracts/isi/offline/kagemusha_terminal_registry_v4.rs:1745 — `option_env!("KAGEMUSHA_BUILD_SOURCE_TREE_SHA256").unwrap_or("unknown"),`

## KAGEMUSHA_SOURCE_SEAL_PYTHON (build: 1)

- build: crates/iroha_core/build.rs:54 — `let python = env::var("KAGEMUSHA_SOURCE_SEAL_PYTHON").unwrap_or_else(|_| "python3".to_owned());`

## LANG (test: 2)

- test: crates/ivm/tests/i18n.rs:14 — `let old_lang = env::var("LANG").ok();`
- test: crates/ivm/tests/i18n.rs:72 — `let old_lang = env::var("LANG").ok();`

## LC_ALL (test: 2)

- test: crates/ivm/tests/i18n.rs:15 — `let old_lc_all = env::var("LC_ALL").ok();`
- test: crates/ivm/tests/i18n.rs:73 — `let old_lc_all = env::var("LC_ALL").ok();`

## LC_MESSAGES (test: 2)

- test: crates/ivm/tests/i18n.rs:16 — `let old_lc_messages = env::var("LC_MESSAGES").ok();`
- test: crates/ivm/tests/i18n.rs:74 — `let old_lc_messages = env::var("LC_MESSAGES").ok();`

## LOCALAPPDATA (prod: 2)

- prod: crates/musubi/src/cache.rs:177 — `std::env::var_os("LOCALAPPDATA").map(PathBuf::from),`
- prod: crates/musubi/src/command.rs:3210 — `let root = std::env::var_os("LOCALAPPDATA")`

## MOCHI_CONFIG (prod: 1)

- prod: mochi/mochi-ui-egui/src/config.rs:484 — `if let Some(value) = env::var_os("MOCHI_CONFIG").filter(|value| !value.is_empty()) {`

## MOCHI_DATA_ROOT (prod: 1)

- prod: mochi/mochi-core/src/supervisor.rs:5101 — `std::env::var_os("MOCHI_DATA_ROOT")`

## MOCHI_DETACHED (prod: 1)

- prod: mochi/mochi-ui-egui/src/sandbox_cli.rs:582 — `if env::var_os("MOCHI_DETACHED").is_some() {`

## MOCHI_TEST_USE_INTERNAL_GENESIS (prod: 1)

- prod: mochi/mochi-core/src/supervisor.rs:4785 — `if std::env::var_os("MOCHI_TEST_USE_INTERNAL_GENESIS").is_some() {`

## NORITO_CHECK_BINDINGS_SYNC (build: 1)

- build: crates/norito/build.rs:17 — `if env::var_os("NORITO_CHECK_BINDINGS_SYNC").is_none() {`

## NORITO_CPU_INFO (tool: 1)

- tool: xtask/src/stage1_bench.rs:68 — `cpu: std::env::var("NORITO_CPU_INFO").ok(),`

## NORITO_CRC64_CUDA_REQUIRE (test: 1)

- test: crates/norito/src/core/simd_crc64.rs:1247 — `if std::env::var_os("NORITO_CRC64_CUDA_REQUIRE").is_none() {`

## NORITO_CRC64_GPU_LIB (test: 1)

- test: crates/norito/src/core/simd_crc64.rs:314 — `let raw = std::env::var_os("NORITO_CRC64_GPU_LIB")?;`

## NORITO_DISABLE_PACKED_STRUCT (test: 1)

- test: crates/norito/src/lib.rs:380 — `match std::env::var_os("NORITO_DISABLE_PACKED_STRUCT") {`

## NORITO_GPU_CRC64_MIN_BYTES (test: 1)

- test: crates/norito/src/core/simd_crc64.rs:68 — `let configured = std::env::var("NORITO_GPU_CRC64_MIN_BYTES")`

## NORITO_PAR_STAGE1_MIN (test: 1)

- test: crates/norito/src/lib.rs:6522 — `std::env::var("NORITO_PAR_STAGE1_MIN")`

## NORITO_SKIP_BINDINGS_SYNC (build: 1)

- build: crates/norito/build.rs:13 — `if env::var_os("NORITO_SKIP_BINDINGS_SYNC").is_some() {`

## NORITO_STAGE1_GPU_MIN_BYTES (test: 1)

- test: crates/norito/src/lib.rs:6556 — `std::env::var("NORITO_STAGE1_GPU_MIN_BYTES")`

## NORITO_TRACE (test: 3)

- test: crates/norito/src/lib.rs:158 — `std::env::var_os("NORITO_TRACE").is_some()`
- test: crates/norito/src/lib.rs:163 — `*ENABLED.get_or_init(|| std::env::var_os("NORITO_TRACE").is_some())`
- test: crates/norito/src/lib.rs:179 — `let env_enabled = env::var_os("NORITO_TRACE").is_some();`

## NOTIFY_SOCKET (test: 1)

- test: crates/irohad/src/runtime_provider_broker/launcher.rs:665 — `let notify_socket = std::env::var_os("NOTIFY_SOCKET")`

## NVCC (build: 1)

- build: crates/ivm/build.rs:297 — `.or_else(|_| env::var("NVCC"))`

## OUT_DIR (build: 7, prod: 15, test: 3)

- build: crates/connect_norito_bridge/build.rs:22 — `let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));`
- build: crates/fastpq_prover/build.rs:109 — `let out_dir = PathBuf::from(env::var("OUT_DIR").map_err(|err| err.to_string())?);`
- build: crates/iroha_data_model/build.rs:13 — `let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));`
- prod: crates/iroha_data_model/src/lib.rs:228 — `include!(concat!(env!("OUT_DIR"), "/build_consts.rs"));`
- build: crates/ivm/build.rs:118 — `let out_dir = PathBuf::from(env::var("OUT_DIR")?);`
- build: crates/ivm/build.rs:189 — `let out_dir = PathBuf::from(env::var("OUT_DIR")?);`
- build: crates/ivm/build.rs:419 — `if let Some(out_dir) = env::var_os("OUT_DIR") {`
- prod: crates/ivm/src/cuda.rs:30 — `static PTX: &str = include_str!(concat!(env!("OUT_DIR"), "/add.ptx"));`
- prod: crates/ivm/src/cuda.rs:31 — `static VEC_PTX: &str = include_str!(concat!(env!("OUT_DIR"), "/vector.ptx"));`
- prod: crates/ivm/src/cuda.rs:32 — `static SHA_PTX: &str = include_str!(concat!(env!("OUT_DIR"), "/sha256.ptx"));`
- prod: crates/ivm/src/cuda.rs:33 — `static SHA_LEAVES_PTX: &str = include_str!(concat!(env!("OUT_DIR"), "/sha256_leaves.ptx"));`
- prod: crates/ivm/src/cuda.rs:34 — `static POSEIDON_PTX: &str = include_str!(concat!(env!("OUT_DIR"), "/poseidon.ptx"));`
- prod: crates/ivm/src/cuda.rs:35 — `static SHA3_PTX: &str = include_str!(concat!(env!("OUT_DIR"), "/sha3.ptx"));`
- prod: crates/ivm/src/cuda.rs:36 — `static AES_PTX: &str = include_str!(concat!(env!("OUT_DIR"), "/aes.ptx"));`
- prod: crates/ivm/src/cuda.rs:37 — `static BN254_PTX: &str = include_str!(concat!(env!("OUT_DIR"), "/bn254.ptx"));`
- prod: crates/ivm/src/cuda.rs:38 — `static SIG_PTX: &str = include_str!(concat!(env!("OUT_DIR"), "/signature.ptx"));`
- prod: crates/ivm/src/cuda.rs:39 — `static SHA_PAIRS_PTX: &str = include_str!(concat!(env!("OUT_DIR"), "/sha256_pairs_reduce.ptx"));`
- prod: crates/ivm/src/cuda.rs:41 — `static BITONIC_PTX: &str = include_str!(concat!(env!("OUT_DIR"), "/bitonic_sort.ptx"));`
- test: crates/ivm/src/gpu_manager.rs:377 — `static ADD_PTX: &str = include_str!(concat!(env!("OUT_DIR"), "/add.ptx"));`
- prod: crates/ivm/src/ivm.rs:244 — `include!(concat!(env!("OUT_DIR"), "/syscall_signatures.rs"));`
- test: crates/ivm/src/ptx_tests.rs:7 — `let out_dir = env!("OUT_DIR");`
- test: crates/ivm/tests/ptx_kernels.rs:9 — `let out_dir = env!("OUT_DIR");`
- build: crates/kotodama_lang/build.rs:411 — `let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo supplies OUT_DIR"));`
- prod: crates/kotodama_lang/src/i18n/mod.rs:11 — `include_bytes!(concat!(env!("OUT_DIR"), "/kotodama_i18n_v1_offsets.bin"));`
- prod: crates/kotodama_lang/src/lexer.rs:122 — `include!(concat!(env!("OUT_DIR"), "/kotodama_v1_lexical.rs"));`

## PATH (prod: 2, test: 1, tool: 1)

- prod: crates/irohad/src/soracloud_runtime.rs:15727 — `let mut search_roots = std::env::var_os("PATH")`
- test: integration_tests/tests/kotodama_examples.rs:21 — `let path = env::var_os("PATH")?;`
- prod: mochi/mochi-core/src/supervisor.rs:1277 — `let path_var = env::var_os("PATH")?;`
- tool: tools/sora-vpn-backend/src/main.rs:1198 — `let Some(path) = env::var_os("PATH") else {`

## PATHEXT (prod: 1)

- prod: crates/irohad/src/soracloud_runtime.rs:15759 — `std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_owned());`

## PRINT_SORACLES_FIXTURES (test: 1)

- test: crates/iroha_data_model/src/oracle/mod.rs:3329 — `if std::env::var_os("PRINT_SORACLES_FIXTURES").is_some() {`

## PRINT_TORII_SPEC (test: 1)

- test: crates/iroha_torii/src/openapi.rs:1408 — `if std::env::var("PRINT_TORII_SPEC").is_ok() {`

## PROFILE (build: 2, test: 4)

- build: crates/iroha_sccp/build.rs:29 — `let profile = env::var("PROFILE").expect("Cargo must provide the exact build profile");`
- test: crates/iroha_test_network/src/lib.rs:1872 — `if let Ok(profile) = std::env::var("PROFILE") {`
- build: integration_tests/build.rs:64 — `let profile = if env::var("PROFILE").ok().as_deref() == Some("release") {`
- test: integration_tests/src/binary_resolver.rs:247 — `if let Ok(profile) = std::env::var("PROFILE")`
- test: integration_tests/src/kagami.rs:76 — `let profile = env::var("PROFILE").unwrap_or_else(|_| "debug".to_owned());`
- test: integration_tests/tests/taira_public_localnet.rs:2866 — `std::env::var("PROFILE").wrap_err("PROFILE must be set by the release launcher")?;`

## PYTHON3 (test: 1)

- test: crates/sorafs_car/tests/taikai_viewer_cli.rs:30 — `let python = env::var("PYTHON3").unwrap_or_else(|_| "python3".to_string());`

## PYTHONPATH (test: 1)

- test: crates/iroha_cli/tests/cli_smoke.rs:4650 — `match env::var("PYTHONPATH") {`

## REPO_PROOF_DIGEST_OUT (test: 1)

- test: crates/iroha_core/src/smartcontracts/isi/repo.rs:2590 — `if let Ok(path) = std::env::var("REPO_PROOF_DIGEST_OUT") {`

## REPO_PROOF_SNAPSHOT_OUT (test: 1)

- test: crates/iroha_core/src/smartcontracts/isi/repo.rs:2578 — `if let Ok(path) = std::env::var("REPO_PROOF_SNAPSHOT_OUT") {`

## RUSTC (build: 1)

- build: crates/iroha_sccp/build.rs:17 — `let rustc = env::var_os("RUSTC").expect("Cargo must provide RUSTC to the SCCP build script");`

## RUST_LOG (prod: 2, test: 4)

- test: crates/iroha_test_network/src/lib.rs:12297 — `let original = env::var("RUST_LOG").ok();`
- test: crates/iroha_test_network/src/lib.rs:12313 — `let original = env::var("RUST_LOG").ok();`
- prod: crates/izanami/src/chaos.rs:2427 — `if let Ok(filter) = std::env::var("RUST_LOG") {`
- prod: crates/izanami/src/config.rs:652 — `let filter = std::env::var("RUST_LOG").unwrap_or_else(|_| default_filter.to_string());`
- test: integration_tests/tests/sumeragi_kagami_localnet.rs:145 — `if std::env::var_os("RUST_LOG").is_none() {`
- test: integration_tests/tests/taira_public_localnet.rs:549 — `if std::env::var_os("RUST_LOG").is_none() {`

## RUST_MIN_STACK (prod: 1)

- prod: crates/iroha_core/src/privacy_release_evidence/tests.rs:546 — `privacy_release_exact_check!(eq => std::env::var("RUST_MIN_STACK").as_deref(), Ok("1048576"), "the child must exercise the release override under a hostile one-MiB default");`

## SM_PERF_CPU_LABEL (prod: 2)

- prod: crates/iroha_crypto/src/bin/sm_perf_check.rs:712 — `if let Ok(cpu) = env::var("SM_PERF_CPU_LABEL") {`
- prod: crates/iroha_crypto/src/bin/sm_perf_check.rs:754 — `if let Ok(cpu) = env::var("SM_PERF_CPU_LABEL") {`

## SORAFS_NODE_SKIP_INGEST_TESTS (test: 1)

- test: crates/sorafs_node/tests/cli.rs:19 — `std::env::var("SORAFS_NODE_SKIP_INGEST_TESTS").map_or(true, |value| value != "1")`

## SORAFS_TORII_SKIP_INGEST_TESTS (test: 1)

- test: crates/iroha_torii/tests/sorafs_discovery.rs:140 — `std::env::var("SORAFS_TORII_SKIP_INGEST_TESTS").map_or(true, |value| value != "1")`

## SORANET_VPN_INTERFACE (test: 1, tool: 1)

- tool: tools/sora-vpn-helper/src/main.rs:2288 — `env::var("SORANET_VPN_INTERFACE")`
- test: tools/sora-vpn-helper/src/main.rs:3143 — `let original = env::var_os("SORANET_VPN_INTERFACE");`

## SORANET_VPN_STATE_FILE (tool: 1)

- tool: tools/sora-vpn-helper/src/main.rs:2251 — `env::var("SORANET_VPN_STATE_FILE")`

## SUMERAGI_ADVERSARIAL_ARTIFACT_DIR (test: 1)

- test: integration_tests/tests/sumeragi_adversarial.rs:2192 — `let Ok(dir) = std::env::var("SUMERAGI_ADVERSARIAL_ARTIFACT_DIR") else {`

## SUMERAGI_BASELINE_ARTIFACT_DIR (prod: 1, test: 1)

- prod: crates/build-support/src/bin/sumeragi_baseline_report.rs:44 — `std::env::var("SUMERAGI_BASELINE_ARTIFACT_DIR").map_err(|_| {`
- test: integration_tests/tests/sumeragi_npos_performance.rs:1092 — `let dir = match std::env::var("SUMERAGI_BASELINE_ARTIFACT_DIR") {`

## SUMERAGI_DA_ARTIFACT_DIR (prod: 1)

- prod: crates/build-support/src/bin/sumeragi_da_report.rs:44 — `[] => PathBuf::from(std::env::var("SUMERAGI_DA_ARTIFACT_DIR").map_err(|_| {`

## SystemRoot (prod: 1)

- prod: crates/fastpq_prover/src/backend.rs:581 — `env::var_os("SystemRoot").map(PathBuf::from)`

## TARGET (build: 2, prod: 1, tool: 2)

- prod: crates/build-support/src/lib.rs:30 — `let target = env::var("TARGET").unwrap_or_else(|_| "unknown".to_owned());`
- build: crates/iroha_sccp/build.rs:28 — `let target = env::var("TARGET").expect("Cargo must provide the exact target triple");`
- build: crates/ivm/build.rs:28 — `if let Ok(target) = env::var("TARGET") {`
- tool: xtask/src/poseidon_bench.rs:88 — `target: std::env::var("TARGET")`
- tool: xtask/src/stage1_bench.rs:62 — `target: std::env::var("TARGET")`

## TEST_LOG_FILTER (prod: 1)

- prod: crates/iroha_logger/src/lib.rs:131 — `filter: std::env::var("TEST_LOG_FILTER")`

## TEST_LOG_LEVEL (prod: 1)

- prod: crates/iroha_logger/src/lib.rs:127 — `level: std::env::var("TEST_LOG_LEVEL")`

## TEST_NETWORK_CARGO (test: 1)

- test: crates/iroha_test_network/src/lib.rs:2561 — `std::env::var("TEST_NETWORK_CARGO").unwrap_or_else(|_| "cargo".to_owned());`

## TEST_NETWORK_IROHAD_FEATURES (test: 5)

- test: integration_tests/tests/nexus/cross_dataspace_zk_stark_localnet.rs:212 — `std::env::var("TEST_NETWORK_IROHAD_FEATURES")`
- test: integration_tests/tests/privacy_exact12_activation_network.rs:72 — `let enabled = std::env::var("TEST_NETWORK_IROHAD_FEATURES")`
- test: integration_tests/tests/privacy_exact12_zk_x509_network.rs:107 — `let enabled = std::env::var("TEST_NETWORK_IROHAD_FEATURES")`
- test: integration_tests/tests/zk_ace_localnet.rs:62 — `let enabled = std::env::var("TEST_NETWORK_IROHAD_FEATURES")`
- test: integration_tests/tests/zk_stark_network.rs:78 — `std::env::var("TEST_NETWORK_IROHAD_FEATURES")`

## TORII_MOCK_HARNESS_METRICS_PATH (tool: 1)

- tool: xtask/src/bin/torii_mock_harness.rs:105 — `metrics_path: env::var("TORII_MOCK_HARNESS_METRICS_PATH")`

## TORII_MOCK_HARNESS_REPO_ROOT (tool: 1)

- tool: xtask/src/bin/torii_mock_harness.rs:108 — `repo_root: env::var("TORII_MOCK_HARNESS_REPO_ROOT")`

## TORII_MOCK_HARNESS_RETRY_TOTAL (tool: 1)

- tool: xtask/src/bin/torii_mock_harness.rs:296 — `env::var("TORII_MOCK_HARNESS_RETRY_TOTAL")`

## TORII_MOCK_HARNESS_RUNNER (tool: 1)

- tool: xtask/src/bin/torii_mock_harness.rs:111 — `runner: env::var("TORII_MOCK_HARNESS_RUNNER")`

## TORII_MOCK_HARNESS_SDK (tool: 1)

- tool: xtask/src/bin/torii_mock_harness.rs:103 — `sdk: env::var("TORII_MOCK_HARNESS_SDK").unwrap_or_else(|_| "android".to_string()),`

## TORII_OPENAPI_TOKEN (tool: 2)

- tool: xtask/src/main.rs:13870 — `if let Ok(single) = std::env::var("TORII_OPENAPI_TOKEN")`
- tool: xtask/src/main.rs:13919 — `let mut token_header = std::env::var("TORII_OPENAPI_TOKEN")`

## UPDATE_FIXTURES (test: 2)

- test: crates/iroha_core/tests/pin_registry.rs:118 — `if env::var_os("UPDATE_FIXTURES").is_some() {`
- test: crates/iroha_core/tests/snapshots.rs:48 — `let update = env::var("UPDATE_FIXTURES")`

## USERPROFILE (prod: 1)

- prod: crates/iroha/src/config.rs:60 — `env::var_os("USERPROFILE").map(PathBuf::from)`

## VERGEN_CARGO_FEATURES (test: 2)

- test: crates/iroha_telemetry/src/metrics.rs:5555 — `cargo_features: option_env!("VERGEN_CARGO_FEATURES")`
- test: crates/irohad/src/main.rs:16251 — `const VERGEN_CARGO_FEATURES: &str = match option_env!("VERGEN_CARGO_FEATURES") {`

## VERGEN_CARGO_TARGET_TRIPLE (prod: 1, test: 1)

- test: crates/iroha_telemetry/src/metrics.rs:5558 — `target_triple: option_env!("VERGEN_CARGO_TARGET_TRIPLE")`
- prod: crates/iroha_telemetry/src/ws.rs:262 — `let vergen_target = option_env!("VERGEN_CARGO_TARGET_TRIPLE").unwrap_or("unknown");`

## VERGEN_GIT_SHA (prod: 2, test: 2)

- prod: crates/iroha_cli/src/main_shared.rs:74 — `const VERGEN_GIT_SHA: &str = match option_env!("VERGEN_GIT_SHA") {`
- test: crates/iroha_telemetry/src/metrics.rs:5549 — `git_commit_sha: option_env!("VERGEN_GIT_SHA")`
- prod: crates/iroha_telemetry/src/ws.rs:261 — `let vergen_git_sha = option_env!("VERGEN_GIT_SHA").unwrap_or("unknown");`
- test: crates/irohad/src/main.rs:16246 — `const VERGEN_GIT_SHA: &str = match option_env!("VERGEN_GIT_SHA") {`

## XDG_CACHE_HOME (prod: 1)

- prod: crates/musubi/src/cache.rs:183 — `if let Some(root) = std::env::var_os("XDG_CACHE_HOME") {`

## XDG_RUNTIME_DIR (tool: 1)

- tool: tools/sora-vpn-helper/src/main.rs:2256 — `if let Some(runtime_dir) = env::var_os("XDG_RUNTIME_DIR") {`

## XDG_STATE_HOME (prod: 1)

- prod: crates/musubi/src/command.rs:3221 — `let root = std::env::var_os("XDG_STATE_HOME")`

## XTASK_TEST_KAGAMI_BIN (test: 2)

- test: xtask/src/kagami_profiles.rs:2369 — `if std::env::var("XTASK_TEST_KAGAMI_BIN").is_err() {`
- test: xtask/src/kagami_profiles.rs:2372 — `let kagami_path = PathBuf::from(std::env::var("XTASK_TEST_KAGAMI_BIN").unwrap());`
