#[test]
fn private_dataspace_manifests_use_the_selected_lane_alias() {
    use std::collections::BTreeSet;

    let peers = build_peers(4, Some(b"private-dataspace-manifest"), 34_080, 34_337)
        .expect("build deterministic manifest validators");
    let expected_peer_ids = peers
        .iter()
        .map(|peer| PeerId::from(peer.public_key.clone()).to_string())
        .collect::<BTreeSet<_>>();

    for (profile, alias) in [
        (SoraProfile::PrivateSbp, "sbp"),
        (SoraProfile::PrivateCbuae, "cbuae"),
    ] {
        let temp = tempfile::tempdir().expect("tmp dir");
        let manifest_directory =
            write_localnet_lane_manifests(temp.path(), Some(profile), &peers, None)
                .expect("write private lane manifest")
                .expect("private lane manifest directory");
        assert_eq!(manifest_directory, temp.path().join("lane-manifests"));
        let manifest_files = fs::read_dir(&manifest_directory)
            .expect("read private lane manifest directory")
            .map(|entry| {
                entry
                    .expect("private lane manifest directory entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect::<Vec<_>>();
        assert_eq!(manifest_files, vec![format!("{alias}.manifest.json")]);

        let manifest: json::Value = json::from_str(
            &fs::read_to_string(manifest_directory.join(format!("{alias}.manifest.json")))
                .expect("read private lane manifest"),
        )
        .expect("parse private lane manifest");
        let manifest_fields = manifest
            .as_object()
            .expect("private lane manifest object")
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>();
        assert_eq!(
            manifest_fields,
            BTreeSet::from(["governance", "lane", "quorum", "validators", "version"])
        );
        assert_eq!(
            manifest.get("lane").and_then(json::Value::as_str),
            Some(alias)
        );
        assert_eq!(
            manifest.get("governance").and_then(json::Value::as_str),
            Some("parliament")
        );
        assert_eq!(
            manifest.get("quorum").and_then(json::Value::as_u64),
            Some(3)
        );
        assert_eq!(
            manifest.get("version").and_then(json::Value::as_u64),
            Some(1)
        );
        let manifest_peer_ids = manifest
            .get("validators")
            .and_then(json::Value::as_array)
            .expect("private lane manifest validators")
            .iter()
            .map(|validator| {
                validator
                    .get("peer_id")
                    .and_then(json::Value::as_str)
                    .expect("private lane manifest peer id")
                    .to_owned()
            })
            .collect::<BTreeSet<_>>();
        assert_eq!(manifest_peer_ids, expected_peer_ids);
    }
}

#[test]
#[allow(clippy::too_many_lines)]
fn dataspace_localnet_binds_paynet_restricted_lane_before_genesis_signing() {
    use std::collections::{BTreeMap, BTreeSet};

    let temp = tempfile::tempdir().expect("tmp dir");
    let peer_count = NonZeroU16::new(4).expect("non-zero");
    let opts = localnet_options(
        (BuildLine::Iroha3, Some(SoraProfile::Dataspace), None),
        peer_count,
        Some("localnet-paynet-dataspace-lane".to_owned()),
        (DEFAULT_BIND_HOST.to_owned(), DEFAULT_PUBLIC_HOST.to_owned()),
        (34080, 34337),
        temp.path().to_path_buf(),
        (0, Vec::new(), None, SumeragiConsensusMode::Npos),
    );

    generate_localnet(&opts, &mut BufWriter::new(Vec::new())).expect("generate localnet");

    let peer_cfg: toml::Value = toml::from_str(
        &fs::read_to_string(temp.path().join("peer0.toml")).expect("read generated peer config"),
    )
    .expect("parse peer config");
    let nexus = peer_cfg
        .get("nexus")
        .and_then(toml::Value::as_table)
        .expect("nexus table");
    assert_eq!(
        nexus.get("lane_count").and_then(toml::Value::as_integer),
        Some(LOCALNET_PAYNET_ALIAS_LANE_COUNT),
        "dataspace profile should declare the PAYNET lane before genesis signing"
    );

    let lane_catalog = nexus
        .get("lane_catalog")
        .and_then(toml::Value::as_array)
        .expect("nexus lane catalog");
    let lanes_by_alias: BTreeMap<_, _> = lane_catalog
        .iter()
        .map(|entry| {
            let entry = entry.as_table().expect("lane entry");
            let alias = entry
                .get("alias")
                .and_then(toml::Value::as_str)
                .expect("lane alias")
                .to_owned();
            let dataspace = entry
                .get("dataspace")
                .and_then(toml::Value::as_str)
                .expect("lane dataspace")
                .to_owned();
            let visibility = entry
                .get("visibility")
                .and_then(toml::Value::as_str)
                .expect("lane visibility")
                .to_owned();
            let governance = entry
                .get("governance")
                .and_then(toml::Value::as_str)
                .map(str::to_owned);
            (alias, (dataspace, visibility, governance))
        })
        .collect();
    assert_eq!(
        lanes_by_alias.get("paynet"),
        Some(&(
            "paynet".to_owned(),
            "restricted".to_owned(),
            Some("parliament".to_owned()),
        ))
    );

    let registry = nexus
        .get("registry")
        .and_then(toml::Value::as_table)
        .expect("dataspace lane manifest registry");
    let manifest_directory = registry
        .get("manifest_directory")
        .and_then(toml::Value::as_str)
        .expect("dataspace lane manifest directory");
    assert_eq!(
        fs::canonicalize(manifest_directory).expect("canonical manifest directory"),
        fs::canonicalize(temp.path().join("lane-manifests"))
            .expect("canonical expected manifest directory")
    );
    let governance = nexus
        .get("governance")
        .and_then(toml::Value::as_table)
        .expect("dataspace governance catalog");
    assert_eq!(
        governance
            .get("default_module")
            .and_then(toml::Value::as_str),
        Some("parliament")
    );
    assert_eq!(
        governance
            .get("modules")
            .and_then(toml::Value::as_table)
            .and_then(|modules| modules.get("parliament"))
            .and_then(toml::Value::as_table)
            .and_then(|module| module.get("module_type"))
            .and_then(toml::Value::as_str),
        Some("parliament_sortition_jit")
    );
    let parliament_params = governance
        .get("modules")
        .and_then(toml::Value::as_table)
        .and_then(|modules| modules.get("parliament"))
        .and_then(toml::Value::as_table)
        .and_then(|module| module.get("params"))
        .and_then(toml::Value::as_table)
        .expect("parliament governance params");
    assert_eq!(
        parliament_params
            .get("selection")
            .and_then(toml::Value::as_str),
        Some("multibody_sortition")
    );
    assert_eq!(
        parliament_params
            .get("approval_flow")
            .and_then(toml::Value::as_str),
        Some("jit")
    );
    let paynet_manifest: json::Value = json::from_str(
        &fs::read_to_string(temp.path().join("lane-manifests/paynet.manifest.json"))
            .expect("read PAYNET lane manifest"),
    )
    .expect("parse PAYNET lane manifest");
    assert_eq!(
        paynet_manifest.get("lane").and_then(json::Value::as_str),
        Some("paynet")
    );
    assert_eq!(
        paynet_manifest
            .get("governance")
            .and_then(json::Value::as_str),
        Some("parliament")
    );
    assert_eq!(
        paynet_manifest
            .get("validators")
            .and_then(json::Value::as_array)
            .map(Vec::len),
        Some(usize::from(peer_count.get()))
    );
    assert_eq!(
        paynet_manifest.get("quorum").and_then(json::Value::as_u64),
        Some(3)
    );

    let dataspace_catalog = nexus
        .get("dataspace_catalog")
        .and_then(toml::Value::as_array)
        .expect("nexus dataspace catalog");
    let dataspaces_by_alias: BTreeMap<_, _> = dataspace_catalog
        .iter()
        .map(|entry| {
            let entry = entry.as_table().expect("dataspace entry");
            let alias = entry
                .get("alias")
                .and_then(toml::Value::as_str)
                .expect("dataspace alias")
                .to_owned();
            let id = entry
                .get("id")
                .and_then(toml::Value::as_integer)
                .expect("dataspace id");
            (alias, id)
        })
        .collect();
    assert_eq!(
        dataspaces_by_alias.get("paynet"),
        Some(
            &i64::try_from(LOCALNET_PAYNET_ALIAS_DATASPACE_ID)
                .expect("PAYNET dataspace id fits i64")
        )
    );

    let routing_policy = nexus
        .get("routing_policy")
        .and_then(toml::Value::as_table)
        .expect("routing policy");
    let account_rules: BTreeSet<_> = routing_policy
        .get("rules")
        .and_then(toml::Value::as_array)
        .expect("routing rules")
        .iter()
        .filter_map(|rule| {
            rule.as_table()
                .and_then(|rule| rule.get("matcher"))
                .and_then(toml::Value::as_table)
                .and_then(|matcher| matcher.get("account"))
                .and_then(toml::Value::as_str)
                .map(str::to_owned)
        })
        .collect();
    assert_eq!(
        account_rules,
        BTreeSet::from(["*@paynet".to_owned(), "*@mibank.paynet".to_owned()])
    );

    let manifest = localnet_genesis_for_opts(&opts);
    let validator_lanes = manifest
        .instructions()
        .filter_map(|instruction| {
            instruction
                .as_any()
                .downcast_ref::<RegisterPublicLaneValidator>()
                .map(|register| register.lane_id.as_u32())
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(
        validator_lanes,
        BTreeSet::from([LaneId::SINGLE.as_u32()]),
        "restricted PAYNET dataspace lane must not be bootstrapped as a public stake-elected lane"
    );

    let source = TomlSource::from_file(temp.path().join("peer0.toml")).expect("read config");
    let parsed = actual::Root::from_toml_source(source).expect("config should parse");
    let expected_hash = iroha_core::da::proof_policy_bundle_hash(&parsed.nexus.lane_config);
    let bytes = fs::read(temp.path().join("genesis.signed.nrt")).expect("read signed genesis");
    let block =
        decode_framed_signed_block(&bytes).expect("decode signed genesis from framed payload");

    assert_eq!(
        block.header().da_proof_policies_hash(),
        Some(expected_hash),
        "signed genesis should embed the PAYNET dataspace proof policy bundle from peer config"
    );
}

#[test]
fn nexus_localnet_signed_genesis_uses_peer_config_da_proof_policies() {
    let temp = tempfile::tempdir().expect("tmp dir");
    let opts = localnet_options(
        (BuildLine::Iroha3, Some(SoraProfile::Nexus), None),
        NonZeroU16::new(4).expect("non-zero"),
        Some("localnet-nexus-da-proof-policy".to_owned()),
        (DEFAULT_BIND_HOST.to_owned(), DEFAULT_PUBLIC_HOST.to_owned()),
        (33080, 33337),
        temp.path().to_path_buf(),
        (0, Vec::new(), None, SumeragiConsensusMode::Npos),
    );

    generate_localnet(&opts, &mut BufWriter::new(Vec::new())).expect("generate localnet");

    let source = TomlSource::from_file(temp.path().join("peer0.toml")).expect("read config");
    let parsed = actual::Root::from_toml_source(source).expect("config should parse");
    let expected_hash = iroha_core::da::proof_policy_bundle_hash(&parsed.nexus.lane_config);
    let expected_confidential_policy_hash =
        iroha_core::state::compute_genesis_confidential_policy_hash(&parsed.zk);

    let bytes = fs::read(temp.path().join("genesis.signed.nrt")).expect("read signed genesis");
    let block =
        decode_framed_signed_block(&bytes).expect("decode signed genesis from framed payload");

    assert_eq!(
        block.header().da_proof_policies_hash(),
        Some(expected_hash),
        "signed genesis should embed the same DA proof policy bundle as peer configs",
    );
    assert_eq!(
        block
            .header()
            .confidential_features()
            .expect("signed genesis should carry confidential feature digest")
            .zk_policy_hash,
        Some(expected_confidential_policy_hash),
        "signed genesis should embed the same genesis confidential policy as peer configs",
    );
}

#[test]
fn permissioned_localnet_pins_gas_limit_without_enabling_gas_fees() {
    let temp = tempfile::tempdir().expect("tmp dir");
    let opts = localnet_options(
        (BuildLine::Iroha3, None, None),
        NonZeroU16::new(4).expect("non-zero"),
        Some("permissioned-gas-metering-only".to_owned()),
        (DEFAULT_BIND_HOST.to_owned(), DEFAULT_PUBLIC_HOST.to_owned()),
        (28080, 28337),
        temp.path().to_path_buf(),
        (
            0,
            Vec::new(),
            Some(1_000),
            SumeragiConsensusMode::Permissioned,
        ),
    );

    generate_localnet(&opts, &mut BufWriter::new(Vec::new())).expect("generate localnet files");

    let manifest = genesis_json_from_path(&temp.path().join("genesis.json"));
    let params = genesis_parameters(&manifest);
    let gas_limit: u64 = params
        .custom()
        .get(&localnet_custom_parameter_id("ivm_gas_limit_per_block"))
        .expect("permissioned localnet should pin the IVM gas limit")
        .payload()
        .try_into_any_norito()
        .expect("gas limit payload should decode");
    assert_eq!(gas_limit, LOCALNET_IVM_GAS_LIMIT_PER_BLOCK);
    assert!(
        !params
            .custom()
            .contains_key(&localnet_custom_parameter_id("ivm_gas_accepted_assets")),
        "permissioned localnet must not enable gas fee assets without bootstrapping XOR"
    );
    assert!(
        !params
            .custom()
            .contains_key(&localnet_custom_parameter_id("ivm_gas_units_per_gas")),
        "permissioned localnet must not override peer gas rates to a charging value"
    );
}

#[test]
fn block_cadence_override_is_signed_into_genesis() {
    let temp = tempfile::tempdir().expect("tmp dir");
    let opts = localnet_options(
        (BuildLine::Iroha3, None, None),
        NonZeroU16::new(4).expect("non-zero"),
        Some("block-time-commit-default".to_owned()),
        (DEFAULT_BIND_HOST.to_owned(), DEFAULT_PUBLIC_HOST.to_owned()),
        (28080, 28337),
        temp.path().to_path_buf(),
        (0, Vec::new(), Some(1_000), SumeragiConsensusMode::Npos),
    );

    generate_localnet(&opts, &mut BufWriter::new(Vec::new())).expect("generate localnet files");

    let genesis_path = temp.path().join("genesis.json");
    let manifest = genesis_json_from_path(&genesis_path);
    let params = genesis_parameters(&manifest);
    assert_eq!(params.sumeragi().block_cadence_ms().get(), 1_000);
    let gas_param_id = localnet_custom_parameter_id("ivm_gas_limit_per_block");
    let gas_limit: u64 = params
        .custom()
        .get(&gas_param_id)
        .expect("localnet should pin the IVM gas limit")
        .payload()
        .try_into_any_norito()
        .expect("gas limit payload should decode");
    assert_eq!(gas_limit, LOCALNET_IVM_GAS_LIMIT_PER_BLOCK);

    let expected_fee_asset = localnet_fee_asset_literal();
    let accepted_assets: Vec<String> = params
        .custom()
        .get(&localnet_custom_parameter_id("ivm_gas_accepted_assets"))
        .expect("localnet should pin accepted IVM gas assets")
        .payload()
        .try_into_any_norito()
        .expect("accepted assets payload should decode");
    assert_eq!(accepted_assets, vec![expected_fee_asset.clone()]);

    let units_per_gas = params
        .custom()
        .get(&localnet_custom_parameter_id("ivm_gas_units_per_gas"))
        .expect("localnet should pin IVM gas rates")
        .payload();
    assert_eq!(
        units_per_gas,
        &localnet_ivm_gas_units_per_gas_payload(&expected_fee_asset)
    );
}

#[test]
fn npos_localnet_keeps_payload_for_fast_block_cadence() {
    let temp = tempfile::tempdir().expect("tmp dir");
    let opts = localnet_options(
        (BuildLine::Iroha3, None, None),
        NonZeroU16::new(4).expect("non-zero"),
        Some("npos-fast-timeouts".to_owned()),
        (DEFAULT_BIND_HOST.to_owned(), DEFAULT_PUBLIC_HOST.to_owned()),
        (38180, 38437),
        temp.path().to_path_buf(),
        (0, Vec::new(), Some(333), SumeragiConsensusMode::Npos),
    );

    generate_localnet(&opts, &mut BufWriter::new(Vec::new())).expect("generate localnet files");

    let genesis_path = temp.path().join("genesis.json");
    let manifest = genesis_json_from_path(&genesis_path);
    let params = genesis_parameters(&manifest);
    assert_eq!(params.sumeragi().block_cadence_ms().get(), 333);
    let npos = params
        .custom()
        .get(&SumeragiNposParameters::parameter_id())
        .and_then(SumeragiNposParameters::from_custom_parameter)
        .expect("npos parameters must be present");
    assert_eq!(npos.seat_band_pct(), 100);
    assert_eq!(npos.min_self_bond(), &Quantity::from(1_u64));
}

#[test]
fn npos_localnet_keeps_genesis_under_transaction_cap() {
    let temp = tempfile::tempdir().expect("tmp dir");
    let opts = localnet_options(
        (BuildLine::Iroha3, None, None),
        NonZeroU16::new(4).expect("non-zero"),
        Some("npos-genesis-cap".to_owned()),
        (DEFAULT_BIND_HOST.to_owned(), DEFAULT_PUBLIC_HOST.to_owned()),
        (38280, 38537),
        temp.path().to_path_buf(),
        (0, Vec::new(), Some(333), SumeragiConsensusMode::Npos),
    );

    generate_localnet(&opts, &mut BufWriter::new(Vec::new())).expect("generate localnet files");

    let genesis_path = temp.path().join("genesis.json");
    let transactions = RawGenesisTransaction::from_path(&genesis_path)
        .expect("parse generated genesis")
        .normalize()
        .expect("normalize generated genesis")
        .transactions;
    assert!(
        transactions.len() <= 16,
        "localnet genesis must stay within the block validation transaction cap"
    );
}

#[test]
fn client_config_is_written_and_parsable() {
    let tmp = tempfile::tempdir().expect("tmp dir");
    let host =
        CanonicalHost::parse(DEFAULT_PUBLIC_HOST, "--public-host").expect("canonicalize host");
    write_client_config(
        tmp.path(),
        8080,
        &host,
        DEFAULT_CHAIN_ID,
        None,
        &localnet_client_identity(None, false).expect("default client"),
    )
    .expect("write client config");
    let contents = fs::read_to_string(tmp.path().join("client.toml")).expect("read client config");
    assert!(contents.contains("private_key = \"802620"));
    let value: toml::Value = toml::from_str(&contents).expect("parse client config");
    assert_eq!(
        value
            .get("torii_url")
            .and_then(toml::Value::as_str)
            .unwrap_or_default(),
        "http://127.0.0.1:8080/"
    );
    let account = value
        .get("account")
        .and_then(toml::Value::as_table)
        .expect("account table");
    assert_eq!(
        account.get("domain").and_then(toml::Value::as_str),
        Some(CLIENT_ACCOUNT_DOMAIN)
    );
    assert!(
        !account.contains_key("chain_discriminant"),
        "default localnet client config should not force an I105 prefix"
    );
}

#[test]
fn client_config_records_chain_discriminant_when_known() {
    let tmp = tempfile::tempdir().expect("tmp dir");
    let host =
        CanonicalHost::parse(DEFAULT_PUBLIC_HOST, "--public-host").expect("canonicalize host");
    write_client_config(
        tmp.path(),
        8080,
        &host,
        DEFAULT_CHAIN_ID,
        Some(369),
        &localnet_client_identity(None, false).expect("default client"),
    )
    .expect("write client config");
    let contents = fs::read_to_string(tmp.path().join("client.toml")).expect("read client config");
    let value: toml::Value = toml::from_str(&contents).expect("parse client config");
    let account = value
        .get("account")
        .and_then(toml::Value::as_table)
        .expect("account table");
    assert_eq!(
        account
            .get("chain_discriminant")
            .and_then(toml::Value::as_integer),
        Some(369)
    );
}

#[test]
fn generated_permissioned_localnet_grants_operator_exact_fee_asset_mint_permission() {
    let temp = tempfile::tempdir().expect("make temp dir");
    let opts = localnet_options(
        (BuildLine::Iroha3, None, None),
        NonZeroU16::new(4).expect("non-zero"),
        Some("permissioned-faucet-mint-permission".to_owned()),
        (
            DEFAULT_PUBLIC_HOST.to_owned(),
            DEFAULT_PUBLIC_HOST.to_owned(),
        ),
        (29080, 33337),
        temp.path().to_path_buf(),
        (0, Vec::new(), None, SumeragiConsensusMode::Permissioned),
    );

    generate_localnet(&opts, &mut BufWriter::new(Vec::new())).expect("generate localnet");

    let operator =
        localnet_ephemeral_identity(opts.seed.as_deref().map(str::as_bytes), b"operator-root")
            .expect("derive generated operator");
    let expected_permission = CanMintAssetWithDefinition {
        asset_definition: localnet_fee_asset_definition_id(),
    };
    let manifest = RawGenesisTransaction::from_path(temp.path().join("genesis.json"))
        .expect("parse generated genesis");
    let operator_mint_permissions = manifest
        .instructions()
        .filter_map(|instruction| instruction.as_any().downcast_ref::<GrantBox>())
        .filter_map(|grant| match grant {
            GrantBox::Permission(grant) if grant.destination() == &operator.account_id => {
                CanMintAssetWithDefinition::try_from(grant.object()).ok()
            }
            _ => None,
        })
        .collect::<Vec<_>>();

    assert_eq!(operator_mint_permissions, vec![expected_permission]);
}

#[test]
fn generated_nexus_localnet_mints_fee_asset_to_client_signer() {
    let temp = tempfile::tempdir().expect("make temp dir");
    let opts = localnet_options(
        (BuildLine::Iroha3, Some(SoraProfile::Nexus), None),
        NonZeroU16::new(4).expect("non-zero"),
        Some("Iroha".to_owned()),
        (
            DEFAULT_PUBLIC_HOST.to_owned(),
            DEFAULT_PUBLIC_HOST.to_owned(),
        ),
        (29080, 33337),
        temp.path().to_path_buf(),
        (0, Vec::new(), None, SumeragiConsensusMode::Npos),
    );

    generate_localnet(&opts, &mut BufWriter::new(Vec::new())).expect("generate localnet");

    let contents =
        fs::read_to_string(temp.path().join("genesis.json")).expect("read generated genesis");
    let client_account_id = account_id_runtime_literal(
        &localnet_client_account_id(),
        /* chain_discriminant */ None,
    );
    let expected_mint = format!(
        "\"destination\": \"{}#{}\"",
        localnet_fee_asset_literal(),
        client_account_id
    );
    assert!(
        contents.contains(&expected_mint),
        "generated genesis should fund the client signer fee asset"
    );
    assert!(
        contents.contains(&LOCALNET_FAUCET_AUTHORITY_BALANCE.to_string()),
        "generated genesis should give the reused local faucet signer enough XOR for repeated claims"
    );
}

#[test]
fn npos_localnet_seeds_exact_onboarding_fee_sponsor_program() {
    let opts = localnet_options(
        (BuildLine::Iroha3, Some(SoraProfile::Nexus), None),
        NonZeroU16::new(4).expect("non-zero"),
        Some("typed-fee-sponsor".to_owned()),
        (
            DEFAULT_PUBLIC_HOST.to_owned(),
            DEFAULT_PUBLIC_HOST.to_owned(),
        ),
        (29_080, 33_337),
        PathBuf::from("unused"),
        (0, Vec::new(), None, SumeragiConsensusMode::Npos),
    );
    let (genesis_public_key, _) =
        generate_genesis_key_pair(opts.seed.as_deref().map(str::as_bytes), GENESIS_SEED)
            .expect("derive expected genesis sponsor");
    let expected_program = localnet_fee_sponsor_program_id(&AccountId::new(genesis_public_key));
    let expected_client = localnet_client_account_id();
    let manifest = localnet_genesis_for_opts(&opts);

    let created = manifest
        .instructions()
        .filter_map(|instruction| {
            instruction
                .as_any()
                .downcast_ref::<CreateFeeSponsorProgram>()
        })
        .collect::<Vec<_>>();
    assert_eq!(created.len(), 1);
    assert_eq!(created[0].program().id, expected_program);

    let staged = manifest
        .instructions()
        .filter_map(|instruction| {
            instruction
                .as_any()
                .downcast_ref::<StageFeeSponsorProgramRevision>()
        })
        .collect::<Vec<_>>();
    assert_eq!(staged.len(), 1);
    assert_eq!(staged[0].revision().program_id, expected_program);
    assert_eq!(staged[0].revision().revision, 1);
    staged[0]
        .revision()
        .validate()
        .expect("localnet sponsor revision must validate");

    let enrollment = manifest
        .instructions()
        .filter_map(|instruction| {
            instruction
                .as_any()
                .downcast_ref::<EnrollFeeSponsorBeneficiary>()
        })
        .find(|enrollment| enrollment.program_id() == &expected_program)
        .expect("client enrollment for exact localnet program");
    assert_eq!(enrollment.beneficiary(), &expected_client);

    let has_exact_permission = manifest
        .instructions()
        .filter_map(|instruction| instruction.as_any().downcast_ref::<GrantBox>())
        .filter_map(|grant| match grant {
            GrantBox::Permission(grant) if grant.destination() == &expected_client => {
                CanEnrollFeeSponsorProgram::try_from(grant.object()).ok()
            }
            _ => None,
        })
        .any(|permission| permission.program_id == expected_program);
    assert!(has_exact_permission);
}

#[test]
fn generated_nexus_localnet_serves_xor_faucet_from_client_signer() {
    let temp = tempfile::tempdir().expect("make temp dir");
    let opts = localnet_options(
        (BuildLine::Iroha3, Some(SoraProfile::Nexus), None),
        NonZeroU16::new(4).expect("non-zero"),
        Some("localnet-faucet-config".to_owned()),
        (
            DEFAULT_PUBLIC_HOST.to_owned(),
            DEFAULT_PUBLIC_HOST.to_owned(),
        ),
        (29080, 33337),
        temp.path().to_path_buf(),
        (0, Vec::new(), None, SumeragiConsensusMode::Npos),
    );

    generate_localnet(&opts, &mut BufWriter::new(Vec::new())).expect("generate localnet");

    let peer_cfg: toml::Value = toml::from_str(
        &fs::read_to_string(temp.path().join("peer0.toml")).expect("read peer config"),
    )
    .expect("parse peer config");
    let faucet = peer_cfg
        .get("torii")
        .and_then(toml::Value::as_table)
        .and_then(|torii| torii.get("faucet"))
        .and_then(toml::Value::as_table)
        .expect("torii faucet table");
    assert_eq!(
        faucet.get("enabled").and_then(toml::Value::as_bool),
        Some(true)
    );
    let expected_authority = localnet_client_account_literal(None);
    let expected_fee_asset = localnet_fee_asset_literal();
    assert_eq!(
        faucet.get("authority").and_then(toml::Value::as_str),
        Some(expected_authority.as_str())
    );
    assert!(faucet.get("private_key").is_none());
    assert_eq!(
        faucet
            .get("private_key_file")
            .and_then(toml::Value::as_str)
            .map(PathBuf::from),
        Some(
            temp.path()
                .canonicalize()
                .expect("canonical localnet root")
                .join(LOCALNET_RUNTIME_DIRECTORY)
                .join(LOCALNET_OPERATOR_SIGNER_KEY_FILE)
        )
    );
    assert_eq!(
        faucet
            .get("asset_definition_id")
            .and_then(toml::Value::as_str),
        Some(expected_fee_asset.as_str())
    );
    assert_eq!(
        faucet.get("amount").and_then(toml::Value::as_str),
        Some(LOCALNET_FAUCET_AMOUNT)
    );
    assert_eq!(
        faucet
            .get("pow_vrf_seed_enabled")
            .and_then(toml::Value::as_bool),
        Some(false)
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn generated_nexus_localnet_keeps_fee_asset_convertible_for_taira_wallets() {
    let temp = tempfile::tempdir().expect("make temp dir");
    let opts = localnet_options(
        (BuildLine::Iroha3, Some(SoraProfile::Nexus), None),
        NonZeroU16::new(4).expect("non-zero"),
        Some("localnet-fee-asset-convertible".to_owned()),
        (
            DEFAULT_PUBLIC_HOST.to_owned(),
            DEFAULT_PUBLIC_HOST.to_owned(),
        ),
        (29080, 33337),
        temp.path().to_path_buf(),
        (0, Vec::new(), None, SumeragiConsensusMode::Npos),
    );

    generate_localnet(&opts, &mut BufWriter::new(Vec::new())).expect("generate localnet");

    let peer_cfg: toml::Value = toml::from_str(
        &fs::read_to_string(temp.path().join("peer0.toml")).expect("read peer config"),
    )
    .expect("parse peer config");
    assert_eq!(
        peer_cfg
            .get("zk")
            .and_then(toml::Value::as_table)
            .and_then(|zk| zk.get("halo2"))
            .and_then(toml::Value::as_table)
            .and_then(|halo2| halo2.get("enabled"))
            .and_then(toml::Value::as_bool),
        Some(true),
        "generated TAIRA configs must enable Halo2 verification for shielded sends"
    );

    let manifest = genesis_json_from_path(&temp.path().join("genesis.json"));
    let raw_genesis =
        RawGenesisTransaction::from_path(temp.path().join("genesis.json")).expect("parse genesis");
    let fee_asset_id = localnet_fee_asset_literal();
    let fee_asset = manifest
        .get("transactions")
        .and_then(json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|tx| tx.get("instructions").and_then(json::Value::as_array))
        .flatten()
        .find_map(|instruction| {
            let asset = instruction
                .get("Register")
                .and_then(|register| register.get("AssetDefinition"))?;
            (asset.get("id").and_then(json::Value::as_str) == Some(fee_asset_id.as_str()))
                .then_some(asset)
        })
        .expect("fee asset definition registration");

    assert_eq!(
        fee_asset.get("name").and_then(json::Value::as_str),
        Some("XOR"),
        "generated fee asset should surface as XOR in TAIRA UIs"
    );
    assert_eq!(
        fee_asset
            .get("spec")
            .and_then(|spec| spec.get("scale"))
            .and_then(json::Value::as_u64),
        Some(u64::from(LOCALNET_FEE_ASSET_SCALE)),
        "generated fee asset must use nano-XOR scale for fees and SNS charges"
    );
    assert_eq!(
        fee_asset
            .get("confidential_policy")
            .and_then(|policy| policy.get("mode"))
            .and_then(json::Value::as_str),
        Some("Convertible"),
        "generated fee asset must stay shield-capable for TAIRA wallet flows"
    );

    let transfer_vk_id = localnet_fee_vk_transfer_id();
    let unshield_vk_id = localnet_fee_vk_unshield_id();
    let zk_registration = raw_genesis
        .instructions()
        .find_map(|instruction| {
            instruction
                .as_any()
                .downcast_ref::<iroha_data_model::isi::zk::RegisterZkAsset>()
        })
        .expect("generated fee asset must emit a RegisterZkAsset instruction");

    assert!(
        zk_registration.asset() == &localnet_fee_asset_definition_id(),
        "generated fee asset must emit a RegisterZkAsset instruction for shield flows"
    );
    assert_eq!(
        zk_registration.vk_transfer(),
        &Some(transfer_vk_id.clone()),
        "generated fee asset must advertise a transfer verifier for shielded sends"
    );
    assert_eq!(
        zk_registration.vk_unshield(),
        &Some(unshield_vk_id.clone()),
        "generated fee asset must advertise an unshield verifier for withdrawals"
    );

    let vk_registrations = raw_genesis
        .instructions()
        .filter_map(|instruction| {
            instruction
                .as_any()
                .downcast_ref::<verifying_keys::RegisterVerifyingKey>()
        })
        .collect::<Vec<_>>();
    assert!(
        vk_registrations.iter().any(|register| {
            register.id == transfer_vk_id
                && register.record.is_active()
                && register.record.key.is_some()
                && register.record.max_proof_bytes > 0
                && register.record.circuit_id
                    == confidential_v2::CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID
        }),
        "generated fee asset must register an active confidential transfer verifier"
    );
    assert!(
        vk_registrations.iter().any(|register| {
            register.id == unshield_vk_id
                && register.record.is_active()
                && register.record.key.is_some()
                && register.record.max_proof_bytes > 0
                && register.record.circuit_id
                    == confidential_v2::CONFIDENTIAL_UNSHIELD_V2_CIRCUIT_ID
        }),
        "generated fee asset must register an active confidential unshield verifier"
    );
}

#[test]
fn canonical_host_formats_ipv6_literals_and_urls() {
    let host = CanonicalHost::parse("::1", "--public-host").expect("ipv6 host");
    let literal = host.addr_literal(8080);
    let body = literal::parse("addr", &literal).expect("parse addr literal");
    assert_eq!(body, "[::1]:8080");
    assert_eq!(host.url_host(), "[::1]");
}

#[test]
fn canonical_host_lowercases_names() {
    let host = CanonicalHost::parse("LOCALHOST", "--public-host").expect("host");
    let literal = host.addr_literal(1337);
    let body = literal::parse("addr", &literal).expect("parse addr literal");
    assert_eq!(body, "localhost:1337");
    assert_eq!(host.url_host(), "localhost");
}

#[test]
fn canonical_host_rejects_host_with_port() {
    let err = CanonicalHost::parse("127.0.0.1:8080", "--public-host")
        .expect_err("host with port should fail");
    assert!(err.to_string().contains("without a port"));
}

#[test]
fn canonical_host_rejects_unbalanced_brackets() {
    let err = CanonicalHost::parse("[::1", "--public-host")
        .expect_err("missing closing bracket should fail");
    assert!(err.to_string().contains("unmatched"));
    let err = CanonicalHost::parse("::1]", "--public-host")
        .expect_err("missing opening bracket should fail");
    assert!(err.to_string().contains("unmatched"));
}
