//! Owner, quote-bound, canonical dataspace and stale-policy namespace tests.
use super::*;
use iroha_data_model::sns::fixtures::{default_policy, steward_account};
use iroha_model_base::metadata::Metadata;

fn policy() -> SuffixPolicyV1 {
    let mut value = default_policy();
    value.suffix_id = DOMAIN_NAME_SUFFIX_ID;
    value.suffix = "domain".into();
    value.pricing[0].label_regex = "^[a-z]+\\.universal$".into();
    value
}

#[test]
fn exact_one_year_quote_binds_owner_policy_asset_rent_and_network_deadline() {
    let policy = policy();
    let owner = steward_account();
    let quote = quote_domain(
        &policy,
        DomainId::parse_fully_qualified("developer.universal").unwrap(),
        DataSpaceId::UNIVERSAL,
        owner.clone(),
        10_000,
        Duration::from_secs(600),
    )
    .unwrap();
    assert_eq!(quote.domain, "developer.universal");
    assert_eq!(quote.rent, "0.5".parse().unwrap());
    assert_eq!(quote.valid_until_ms, 310_000);
    let instruction = &quote.request.intents[0];
    assert_eq!(instruction.quote_guard.max_amount, quote.rent);
    assert_eq!(
        instruction.quote_guard.expected_policy_version,
        policy.policy_version
    );
    assert_eq!(
        instruction.quote_guard.expected_payment_asset,
        quote.payment_asset
    );
    assert_eq!(instruction.quote_guard.valid_until_ms, quote.valid_until_ms);
    assert_eq!(instruction.acquisition.term_years, 1);
    assert!(
        matches!(&instruction.intent, AliasIntentV1::Domain(value) if value.owner == owner && value.domain.dataspace_id == DataSpaceId::UNIVERSAL)
    );
    let wire = norito::json::to_vec(&quote.request).unwrap();
    assert_eq!(
        norito::json::from_slice::<AliasSetupPlanRequestV1>(&wire).unwrap(),
        quote.request
    );
}

#[test]
fn namespace_rejects_missing_time_wrong_policy_and_unavailable_one_year_term() {
    let mut policy = policy();
    let domain = DomainId::parse_fully_qualified("developer.universal").unwrap();
    let owner = steward_account();
    for (now, ttl) in [
        (0, Duration::from_secs(60)),
        (u64::MAX, Duration::from_secs(60)),
        (1, Duration::ZERO),
    ] {
        assert!(
            quote_domain(
                &policy,
                domain.clone(),
                DataSpaceId::UNIVERSAL,
                owner.clone(),
                now,
                ttl
            )
            .is_err()
        );
    }
    policy.min_term_years = 2;
    assert!(
        quote_domain(
            &policy,
            domain.clone(),
            DataSpaceId::UNIVERSAL,
            owner.clone(),
            1,
            Duration::from_secs(60)
        )
        .is_err()
    );
    policy.min_term_years = 1;
    policy.suffix_id = DATASPACE_ALIAS_SUFFIX_ID;
    assert!(
        quote_domain(
            &policy,
            domain,
            DataSpaceId::UNIVERSAL,
            owner,
            1,
            Duration::from_secs(60)
        )
        .is_err()
    );
}

#[test]
fn dynamic_dataspace_requires_exact_active_record_and_canonical_numeric_mapping() {
    let selector = NameSelectorV1::new(DATASPACE_ALIAS_SUFFIX_ID, "builders").unwrap();
    let mut record = NameRecordV1::new(
        selector.clone(),
        steward_account(),
        Vec::new(),
        0,
        1,
        100,
        200,
        300,
        Metadata::default(),
    );
    assert_eq!(
        active_dataspace(&record, "builders", 50).unwrap(),
        DataSpaceId::from_hash(&selector.name_hash())
    );
    assert!(active_dataspace(&record, "different", 50).is_err());
    assert!(active_dataspace(&record, "builders", 100).is_err());
    record.name_hash[0] ^= 1;
    assert!(active_dataspace(&record, "builders", 50).is_err());
    record.name_hash = selector.name_hash();
    record.metadata.insert(
        "sns.dataspace_id".parse().unwrap(),
        iroha_primitives::json::Json::new(55_u64),
    );
    assert_eq!(
        active_dataspace(&record, "builders", 50).unwrap(),
        DataSpaceId::new(55)
    );
    record.metadata.insert(
        "sns.dataspace_id".parse().unwrap(),
        iroha_primitives::json::Json::new("55"),
    );
    assert!(active_dataspace(&record, "builders", 50).is_err());
    assert_eq!(catalog_dataspace(&[], "builders").unwrap(), None);
}

#[test]
fn static_catalog_rejects_conflicts_and_preserves_nondefault_ids() {
    let entry = |name: &str, id| NexusDataspaceCatalogStatus {
        alias: name.to_owned(),
        dataspace_id: id,
        ..NexusDataspaceCatalogStatus::default()
    };
    assert_eq!(
        catalog_dataspace(&[entry("builders", 7)], "builders").unwrap(),
        Some(DataSpaceId::new(7))
    );
    assert!(catalog_dataspace(&[entry("builders", 7), entry("builders", 8)], "builders").is_err());
    assert!(catalog_dataspace(&[entry("builders", 7), entry("other", 7)], "builders").is_err());
    assert_eq!(
        catalog_dataspace(&[entry("builders", 7), entry("builders", 7)], "builders").unwrap(),
        Some(DataSpaceId::new(7))
    );
}

fn dataspace_policy() -> SuffixPolicyV1 {
    let mut value = default_policy();
    value.suffix_id = DATASPACE_ALIAS_SUFFIX_ID;
    value.suffix = "dataspace".into();
    value.pricing[0].label_regex = "^[a-z]+$".into();
    value
}

fn account_policy() -> SuffixPolicyV1 {
    let mut value = default_policy();
    value.suffix_id = ACCOUNT_ALIAS_SUFFIX_ID;
    value.suffix = "account-alias".into();
    value.pricing[0].label_regex = "^[a-z]+@[a-z]+$".into();
    value
}

#[test]
fn private_owner_alias_binds_exact_dpn_name_hash_and_rejects_another_scope() {
    let alias = resolve_private_owner_alias("dpn", "admin").unwrap();
    assert_eq!(alias.canonical_text(), "admin@dpn");
    assert_eq!(
        alias.dataspace_id,
        DataSpaceId::from_hash(&private_dataspace_selector("dpn").unwrap().name_hash(),)
    );
    for label in ["", "Admin", " admin", "admin ", "admin@dpn", "admin@other"] {
        assert!(
            resolve_private_owner_alias("dpn", label).is_err(),
            "{label:?}"
        );
    }
    assert!(resolve_private_owner_alias("universal", "admin").is_err());
}

#[test]
fn private_dpn_quote_refuses_changed_account_scope_owner_expiry_and_policy() {
    let owner = steward_account();
    let alias = resolve_private_owner_alias("dpn", "admin").unwrap();
    let selector = NameSelectorV1 {
        version: NameSelectorV1::VERSION,
        suffix_id: ACCOUNT_ALIAS_SUFFIX_ID,
        label: alias.canonical_text(),
    };
    let record = NameRecordV1::new(
        selector,
        owner.clone(),
        vec![],
        0,
        1,
        10_000,
        20_000,
        30_000,
        Metadata::default(),
    );
    let quote = |account_alias, record: Option<&NameRecordV1>, policy: &SuffixPolicyV1| {
        quote_private_dataspace(
            &dataspace_policy(),
            &private_dataspace_selector("dpn").unwrap(),
            owner.clone(),
            1_000,
            Duration::from_secs(60),
            &[],
            &[],
            1,
            None,
            policy,
            account_alias,
            record,
        )
    };
    let paid = quote(alias.clone(), Some(&record), &account_policy()).unwrap();
    assert_eq!(paid.dataspace.canonical_name.as_ref(), "dpn");
    assert_eq!(paid.account_alias.canonical_text(), "admin@dpn");
    assert_eq!(paid.request.intents.len(), 2);
    assert_eq!(paid.rent, "1".parse().unwrap());
    assert!(
        quote(
            resolve_private_owner_alias("other", "admin").unwrap(),
            None,
            &account_policy()
        )
        .is_err()
    );
    for mutation in 0..4 {
        let mut changed = record.clone();
        match mutation {
            0 => changed.owner = iroha_test_samples::gen_account_in("foreign").0,
            1 => changed.expires_at_ms = 1_000,
            2 => changed.ownership_generation = 0,
            _ => changed.name_hash = [0; 32],
        }
        assert!(quote(alias.clone(), Some(&changed), &account_policy()).is_err());
    }
    let mut wrong = account_policy();
    wrong.suffix_id = DATASPACE_ALIAS_SUFFIX_ID;
    assert!(quote(alias.clone(), None, &wrong).is_err());
    wrong = account_policy();
    wrong.min_term_years = 2;
    assert!(quote(alias.clone(), None, &wrong).is_err());
    wrong = account_policy();
    let mut currency = [41; 16];
    currency[6] = 0x49;
    currency[8] = 0x89;
    wrong.payment_asset_id = AssetDefinitionId::from_uuid_bytes(currency)
        .unwrap()
        .to_string();
    assert!(quote(alias, None, &wrong).is_err());
}

#[test]
fn private_dataspace_quote_pays_dataspace_and_owner_alias_without_parent_catalog_changes() {
    let policy = dataspace_policy();
    let selector = private_dataspace_selector("builders").unwrap();
    let owner = steward_account();
    let quote = quote_private_dataspace(
        &policy,
        &selector,
        owner.clone(),
        1_000,
        Duration::from_secs(60),
        &[],
        &[],
        1,
        None,
        &account_policy(),
        resolve_private_owner_alias("builders", "admin").unwrap(),
        None,
    )
    .unwrap();
    assert_eq!(
        quote.dataspace.dataspace_id,
        DataSpaceId::from_hash(&selector.name_hash())
    );
    assert_eq!(quote.dataspace.canonical_name.as_ref(), "builders");
    assert_eq!(quote.valid_until_ms, 61_000);
    assert_eq!(quote.rent, "1".parse().unwrap());
    assert_eq!(quote.account_alias.canonical_text(), "admin@builders");
    assert_eq!(
        quote.account_alias.dataspace_id,
        quote.dataspace.dataspace_id
    );
    assert_eq!(quote.request.intents.len(), 2);
    let intent = &quote.request.intents[0];
    assert!(
        matches!(&intent.intent, AliasIntentV1::Dataspace(value) if value.owner == owner && value.dataspace == quote.dataspace)
    );
    assert_eq!(intent.acquisition.term_years, 1);
    assert_eq!(
        intent.quote_guard.expected_payment_asset,
        quote.payment_asset
    );
    assert_eq!(intent.quote_guard.max_amount, "0.5".parse().unwrap());
    assert_eq!(
        intent.quote_guard.expected_policy_version,
        policy.policy_version
    );
    assert_eq!(intent.quote_guard.valid_until_ms, quote.valid_until_ms);
    let account_intent = &quote.request.intents[1];
    assert!(
        matches!(&account_intent.intent, AliasIntentV1::AccountAlias(value)
        if value.alias == quote.account_alias && value.target_account == owner
        && value.provision == AccountProvisionV1::Existing
        && value.role == AccountAliasRoleV1::Additional)
    );
    assert_eq!(account_intent.acquisition.term_years, 1);
    assert_eq!(
        account_intent.quote_guard.expected_payment_asset,
        quote.payment_asset
    );
    assert_eq!(
        account_intent.quote_guard.max_amount,
        "0.5".parse().unwrap()
    );
    assert_eq!(
        account_intent.quote_guard.valid_until_ms,
        quote.valid_until_ms
    );
    let wire = norito::json::to_vec(&quote.request).unwrap();
    assert_eq!(
        norito::json::from_slice::<AliasSetupPlanRequestV1>(&wire).unwrap(),
        quote.request
    );
    let existing = NameRecordV1::new(
        selector.clone(),
        owner.clone(),
        vec![],
        0,
        1,
        10_000,
        20_000,
        30_000,
        Metadata::default(),
    );
    assert!(
        quote_private_dataspace(
            &policy,
            &selector,
            owner,
            1_000,
            Duration::from_secs(60),
            &[],
            &[],
            1,
            Some(&existing),
            &account_policy(),
            resolve_private_owner_alias("builders", "admin").unwrap(),
            None,
        )
        .is_ok()
    );
}

#[test]
fn private_dataspace_quote_refuses_reserved_aliases_physical_scopes_and_changed_ownership() {
    for alias in [
        "universal",
        "Builders",
        " builders",
        "builders ",
        "a.b",
        "",
        "a@b",
    ] {
        assert!(private_dataspace_selector(alias).is_err(), "{alias:?}");
    }
    let policy = dataspace_policy();
    let selector = private_dataspace_selector("builders").unwrap();
    let id = DataSpaceId::from_hash(&selector.name_hash());
    let owner = steward_account();
    let quote = |policy: &SuffixPolicyV1,
                 now,
                 ttl,
                 catalog: &[NexusDataspaceCatalogStatus],
                 record: Option<&NameRecordV1>| {
        quote_private_dataspace(
            policy,
            &selector,
            owner.clone(),
            now,
            ttl,
            catalog,
            &[],
            1,
            record,
            &account_policy(),
            resolve_private_owner_alias("builders", "admin").unwrap(),
            None,
        )
    };
    for catalog in [
        vec![NexusDataspaceCatalogStatus {
            alias: "builders".into(),
            dataspace_id: 7,
            ..Default::default()
        }],
        vec![NexusDataspaceCatalogStatus {
            alias: "other".into(),
            dataspace_id: id.as_u64(),
            ..Default::default()
        }],
    ] {
        assert!(quote(&policy, 1_000, Duration::from_secs(60), &catalog, None).is_err());
    }
    for (now, ttl) in [
        (0, Duration::from_secs(60)),
        (u64::MAX, Duration::from_secs(60)),
        (1, Duration::ZERO),
    ] {
        assert!(quote(&policy, now, ttl, &[], None).is_err());
    }
    let original = NameRecordV1::new(
        selector.clone(),
        owner.clone(),
        vec![],
        0,
        1,
        10_000,
        20_000,
        30_000,
        Metadata::default(),
    );
    for mutation in 0..4 {
        let mut record = original.clone();
        match mutation {
            0 => record.owner = iroha_test_samples::gen_account_in("foreign").0,
            1 => record.expires_at_ms = 1_000,
            2 => record.ownership_generation = 0,
            3 => {
                record.metadata.insert(
                    "sns.dataspace_id".parse().unwrap(),
                    iroha_primitives::json::Json::new(7_u64),
                );
            }
            _ => unreachable!(),
        }
        assert!(quote(&policy, 1_000, Duration::from_secs(60), &[], Some(&record)).is_err());
    }
    let mut wrong = policy.clone();
    wrong.suffix_id = DOMAIN_NAME_SUFFIX_ID;
    assert!(quote(&wrong, 1_000, Duration::from_secs(60), &[], None).is_err());
    wrong = policy;
    wrong.min_term_years = 2;
    assert!(quote(&wrong, 1_000, Duration::from_secs(60), &[], None).is_err());
}

#[test]
fn private_dataspace_preparation_does_not_dispatch_after_deadline_or_for_invalid_alias() {
    let (account, key) = iroha_test_samples::gen_account_in("tests");
    let network = iroha_data_model::NetworkId::from_genesis_hash(
        iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(
            b"namespace deadline fixture",
        )),
    );
    let table = toml::toml! {
        chain = "namespace-deadline"
        network_id = (network.to_string())
        torii_url = "https://unreachable.invalid/"
        [account]
        chain_discriminant = 753
        public_key = (key.public_key().to_string())
        private_key = (iroha_crypto::ExposedPrivateKey(key.private_key().clone()).to_string())
    };
    let config = Config::load_table("namespace-tests.toml", table).unwrap();
    assert_eq!(config.account, account);
    let error = prepare_private_dataspace_request(&config, "builders", "admin", Instant::now())
        .unwrap_err();
    assert!(error.to_string().contains("deadline expired"));
    assert!(
        prepare_private_dataspace_request(
            &config,
            "universal",
            "admin",
            Instant::now() + Duration::from_secs(1)
        )
        .is_err()
    );
}

const DAY_MS: u64 = 24 * 60 * 60 * 1000;

fn dataspace_lease(alias: &str, owner: &AccountId, now: u64, remaining: u64) -> NameRecordV1 {
    NameRecordV1::new(
        private_dataspace_selector(alias).unwrap(),
        owner.clone(),
        Vec::new(),
        0,
        1,
        now + remaining,
        now + remaining + DAY_MS,
        now + remaining + 2 * DAY_MS,
        Metadata::default(),
    )
}

fn owner_alias_lease(alias: &str, owner: &AccountId, now: u64, remaining: u64) -> NameRecordV1 {
    let resolved = resolve_private_owner_alias(alias, "admin").unwrap();
    NameRecordV1::new(
        NameSelectorV1 {
            version: NameSelectorV1::VERSION,
            suffix_id: ACCOUNT_ALIAS_SUFFIX_ID,
            label: resolved.canonical_text(),
        },
        owner.clone(),
        Vec::new(),
        0,
        1,
        now + remaining,
        now + remaining + DAY_MS,
        now + remaining + 2 * DAY_MS,
        Metadata::default(),
    )
}

fn physical(alias: &str) -> NexusDataspaceCatalogStatus {
    NexusDataspaceCatalogStatus {
        alias: alias.into(),
        dataspace_id: DataSpaceId::from_hash(
            &private_dataspace_selector(alias).unwrap().name_hash(),
        )
        .as_u64(),
        ..NexusDataspaceCatalogStatus::default()
    }
}

/// A parent height above every fixture retirement, so only the case under test can refuse.
const PARENT_HEIGHT: u64 = 12_701;
/// Taira's catalogued `cbsi` identity, the hash-derived SNS id a private root must claim.
const CBSI_DATASPACE_ID: u64 = 6_983_892_400_042_691_068;

fn retirement(alias: &str, owner: &AccountId, generation: u64) -> CatalogRetirementV1 {
    CatalogRetirementV1 {
        dataspace_id: DataSpaceId::from_hash(
            &private_dataspace_selector(alias).unwrap().name_hash(),
        ),
        alias: alias.into(),
        owner: owner.clone(),
        ownership_generation: generation,
        lanes: vec![6],
        retirement_height: 12_700,
    }
}

/// The parent's canonical `nexus_dataspace_retirements_v1` payload for `cbsi` (lane 6), exactly
/// as `GET /v1/parameters` serves it: sorted keys and exact integer literals.
fn b1_cbsi_payload(owner: &AccountId, generation: u64, height: u64) -> String {
    let owner = norito::json::to_json(owner).unwrap();
    format!(
        r#"{{"retired":[{{"alias":"cbsi","dataspace_id":6983892400042691068,"lanes":[6],"owner":{owner},"ownership_generation":{generation},"retirement_height":{height}}}],"version":1}}"#
    )
}

#[test]
fn cbsi_physical_catalog_identity_is_the_private_root_name_hash() {
    // Taira's physical catalog pins `cbsi` by its canonical SNS name hash
    // (configs/soranexus/taira/config.toml), so a private root derives the same identifier.
    let selector = private_dataspace_selector("cbsi").unwrap();
    assert_eq!(
        hex::encode(selector.name_hash()),
        "fc4918b622c5eb60bf6cb1e3ef0e95425c04ec1d14c5bbd651a93631c8bae08e"
    );
    assert_eq!(
        DataSpaceId::from_hash(&selector.name_hash()).as_u64(),
        CBSI_DATASPACE_ID
    );
}

#[test]
fn b1_retirement_record_from_get_parameters_parses_exactly() {
    let owner = steward_account();
    let payload = b1_cbsi_payload(&owner, 3, 12_700);
    let expected = CatalogRetirementV1 {
        dataspace_id: DataSpaceId::new(CBSI_DATASPACE_ID),
        alias: "cbsi".into(),
        owner,
        ownership_generation: 3,
        lanes: vec![6],
        retirement_height: 12_700,
    };
    assert_eq!(
        parse_dataspace_retirements(&payload).unwrap(),
        vec![expected.clone()]
    );
    // The `GET /v1/parameters` custom entry, read back from `FindParameters` parameters.
    let entry =
        format!(r#"{{"Custom":{{"id":"nexus_dataspace_retirements_v1","payload":{payload}}}}}"#);
    let parameter: iroha_data_model::parameter::Parameter = norito::json::from_str(&entry).unwrap();
    let mut parameters = iroha_data_model::parameter::Parameters::default();
    assert!(
        parent_retirements(&parameters).unwrap().is_empty(),
        "a parent without any retirement has no record"
    );
    parameters.set_parameter(parameter);
    assert_eq!(parent_retirements(&parameters).unwrap(), vec![expected]);
    assert_eq!(
        DATASPACE_RETIREMENTS_PARAMETER,
        "nexus_dataspace_retirements_v1"
    );
}

#[test]
fn b1_retirement_record_refuses_unknown_versions_and_any_other_layout() {
    let owner = steward_account();
    let owner_json = norito::json::to_json(&owner).unwrap();
    let payload = b1_cbsi_payload(&owner, 3, 12_700);
    let error = parse_dataspace_retirements(&payload.replace(r#""version":1"#, r#""version":2"#))
        .unwrap_err();
    assert!(error.to_string().contains("version 2"), "{error}");
    for malformed in [
        payload.replace(r#""version":1"#, r#""version":0"#),
        payload.replace(r#","version":1"#, ""),
        payload.replace(r#""version":1"#, r#""version":"1""#),
        "[]".to_owned(),
        "not json".to_owned(),
        payload.replace(r#""version":1"#, r#""version":1,"future":0"#),
        payload.replace(
            r#""retirement_height":12700"#,
            r#""retirement_height":12700,"future":0"#,
        ),
        payload.replace(
            r#""ownership_generation":3"#,
            r#""expected_ownership_generation":3"#,
        ),
        payload.replace(r#""lanes":[6],"#, ""),
        payload.replace(r#""lanes":[6]"#, r#""lanes":[0]"#),
        payload.replace(r#""lanes":[6]"#, r#""lanes":[7,6]"#),
        payload.replace(r#""ownership_generation":3"#, r#""ownership_generation":0"#),
        payload.replace(r#""retirement_height":12700"#, r#""retirement_height":1"#),
        payload.replace(
            r#""dataspace_id":6983892400042691068"#,
            r#""dataspace_id":0"#,
        ),
        payload.replace(
            r#""dataspace_id":6983892400042691068"#,
            r#""dataspace_id":"6983892400042691068""#,
        ),
        payload.replace(r#""alias":"cbsi""#, r#""alias":"universal""#),
        payload.replace(&owner_json, r#""not-an-account""#),
    ] {
        assert!(
            parse_dataspace_retirements(&malformed).is_err(),
            "{malformed}"
        );
    }
}

#[test]
fn b1_retirement_admits_only_the_exact_owner_and_generation_after_its_height() {
    let owner = steward_account();
    let foreign = iroha_test_samples::gen_account_in("foreign").0;
    let id = DataSpaceId::new(CBSI_DATASPACE_ID);
    let mut lease = dataspace_lease("cbsi", &owner, 1_000, 365 * DAY_MS);
    lease.ownership_generation = 3;
    let catalog = [physical("cbsi")];
    let admit = |retirements: &[CatalogRetirementV1],
                 signer: &AccountId,
                 record: Option<&NameRecordV1>,
                 height: u64| {
        admit_catalog_collision(&catalog, retirements, "cbsi", id, signer, record, height)
    };
    let record = |owner: &AccountId, generation| {
        parse_dataspace_retirements(&b1_cbsi_payload(owner, generation, 12_700)).unwrap()
    };
    // A record matching the parent's exact JSON admits the retiring owner after its height.
    let exact = record(&owner, 3);
    assert_eq!(
        admit(&exact, &owner, Some(&lease), PARENT_HEIGHT).unwrap(),
        CatalogAdmission::Retired(exact[0].clone())
    );
    assert_eq!(
        admit_catalog_collision(&[physical("other")], &[], "cbsi", id, &owner, None, 0).unwrap(),
        CatalogAdmission::Independent,
        "an uncatalogued name needs no retirement"
    );
    // No record: the parent still executes the dataspace.
    assert!(admit(&[], &owner, Some(&lease), PARENT_HEIGHT).is_err());
    // Wrong generation.
    let error = admit(&record(&owner, 2), &owner, Some(&lease), PARENT_HEIGHT).unwrap_err();
    assert!(error.to_string().contains("generation"), "{error}");
    // Wrong owner: retired by another account, a signer other than the lease owner, or a lease
    // that has since moved to another account.
    assert!(admit(&record(&foreign, 3), &owner, Some(&lease), PARENT_HEIGHT).is_err());
    let mut moved = lease.clone();
    moved.owner = foreign.clone();
    assert!(admit(&exact, &foreign, Some(&moved), PARENT_HEIGHT).is_err());
    assert!(admit(&exact, &owner, Some(&moved), PARENT_HEIGHT).is_err());
    assert!(admit(&exact, &foreign, Some(&lease), PARENT_HEIGHT).is_err());
    // Two matching records, by alias and identifier or by alias alone.
    let error = admit(
        &[exact[0].clone(), exact[0].clone()],
        &owner,
        Some(&lease),
        PARENT_HEIGHT,
    )
    .unwrap_err();
    assert!(error.to_string().contains("more than one"), "{error}");
    let mut renamed = exact[0].clone();
    renamed.dataspace_id = DataSpaceId::new(7);
    assert!(
        admit(
            &[exact[0].clone(), renamed.clone()],
            &owner,
            Some(&lease),
            PARENT_HEIGHT
        )
        .is_err()
    );
    assert!(admit(&[renamed], &owner, Some(&lease), PARENT_HEIGHT).is_err());
    // Re-admission needs a parent block after the retirement.
    for height in [0, 12_699, 12_700] {
        assert!(
            admit(&exact, &owner, Some(&lease), height).is_err(),
            "{height}"
        );
    }
    // An inactive or missing lease cannot be re-admitted.
    let mut inactive = lease.clone();
    inactive.status = NameStatus::GracePeriod;
    assert!(admit(&exact, &owner, Some(&inactive), PARENT_HEIGHT).is_err());
    assert!(admit(&exact, &owner, None, PARENT_HEIGHT).is_err());
    // Another physical entry sharing the derived identifier or alias is never re-admitted.
    let mut shared_id = physical("cbsi");
    shared_id.alias = "elsewhere".into();
    let mut shared_alias = physical("cbsi");
    shared_alias.dataspace_id = 7;
    for catalog in [vec![physical("cbsi"), shared_id], vec![shared_alias]] {
        assert!(
            admit_catalog_collision(
                &catalog,
                &exact,
                "cbsi",
                id,
                &owner,
                Some(&lease),
                PARENT_HEIGHT
            )
            .is_err()
        );
    }
}

#[test]
fn retired_physical_dataspace_quotes_only_for_its_retiring_owner() {
    let owner = steward_account();
    let selector = private_dataspace_selector("builders").unwrap();
    let lease = dataspace_lease("builders", &owner, 1_000, 365 * DAY_MS);
    let quote = |retirements: &[CatalogRetirementV1], record: Option<&NameRecordV1>| {
        quote_private_dataspace(
            &dataspace_policy(),
            &selector,
            owner.clone(),
            1_000,
            Duration::from_secs(60),
            &[physical("builders")],
            retirements,
            PARENT_HEIGHT,
            record,
            &account_policy(),
            resolve_private_owner_alias("builders", "admin").unwrap(),
            None,
        )
    };
    assert!(quote(&[], Some(&lease)).is_err());
    assert!(quote(&[retirement("builders", &owner, 1)], None).is_err());
    let foreign = iroha_test_samples::gen_account_in("foreign").0;
    assert!(quote(&[retirement("builders", &foreign, 1)], Some(&lease)).is_err());
    let admitted = quote(&[retirement("builders", &owner, 1)], Some(&lease)).unwrap();
    assert_eq!(admitted.request.intents.len(), 2);
    assert_eq!(
        admitted.dataspace.dataspace_id,
        DataSpaceId::from_hash(&selector.name_hash())
    );
}

#[test]
fn existing_owner_namespace_is_reused_only_when_both_leases_are_active_and_not_expiring() {
    let owner = steward_account();
    let foreign = iroha_test_samples::gen_account_in("foreign").0;
    let selector = private_dataspace_selector("cbsi").unwrap();
    let account_alias = resolve_private_owner_alias("cbsi", "admin").unwrap();
    let now = 10 * DAY_MS;
    let year = 365 * DAY_MS;
    let classify = |catalog: &[NexusDataspaceCatalogStatus],
                    retirements: &[CatalogRetirementV1],
                    record: Option<&NameRecordV1>,
                    account: Option<&NameRecordV1>| {
        classify_existing_private_namespace(
            &selector,
            &owner,
            now,
            catalog,
            retirements,
            PARENT_HEIGHT,
            record,
            &account_alias,
            account,
        )
        .unwrap()
    };
    let lease = dataspace_lease("cbsi", &owner, now, year);
    let alias_lease = owner_alias_lease("cbsi", &owner, now, year);
    assert_eq!(
        classify(&[], &[], Some(&lease), Some(&alias_lease)),
        ExistingPrivateNamespace::Active {
            dataspace_expires_at_ms: now + year,
            account_alias_expires_at_ms: now + year,
            catalog: CatalogAdmission::Independent,
        }
    );
    assert_eq!(
        classify(&[], &[], None, Some(&alias_lease)),
        ExistingPrivateNamespace::Incomplete
    );
    assert_eq!(
        classify(&[], &[], Some(&lease), None),
        ExistingPrivateNamespace::Incomplete
    );
    let expiring = dataspace_lease("cbsi", &owner, now, 29 * DAY_MS);
    assert_eq!(
        classify(&[], &[], Some(&expiring), Some(&alias_lease)),
        ExistingPrivateNamespace::RenewalDue {
            resource: "dataspace",
            expires_at_ms: now + 29 * DAY_MS,
        }
    );
    let expiring_alias = owner_alias_lease("cbsi", &owner, now, DAY_MS);
    assert_eq!(
        classify(&[], &[], Some(&lease), Some(&expiring_alias)),
        ExistingPrivateNamespace::RenewalDue {
            resource: "account_alias",
            expires_at_ms: now + DAY_MS,
        }
    );
    assert!(within_renewal_window(now + 29 * DAY_MS, now));
    assert!(!within_renewal_window(now + 31 * DAY_MS, now));
    let foreign_lease = dataspace_lease("cbsi", &foreign, now, year);
    let foreign_alias = owner_alias_lease("cbsi", &foreign, now, year);
    assert_eq!(
        classify(&[], &[], Some(&foreign_lease), Some(&alias_lease)),
        ExistingPrivateNamespace::Conflict(ExistingNamespaceConflict::Owner)
    );
    assert_eq!(
        classify(&[], &[], Some(&lease), Some(&foreign_alias)),
        ExistingPrivateNamespace::Conflict(ExistingNamespaceConflict::Owner)
    );
    let mut grace = lease.clone();
    grace.status = NameStatus::GracePeriod;
    let mut pinned = lease.clone();
    pinned.metadata.insert(
        "sns.dataspace_id".parse().unwrap(),
        iroha_primitives::json::Json::new(7_u64),
    );
    let mut lapsed_alias = alias_lease.clone();
    lapsed_alias.expires_at_ms = now;
    for (record, account) in [
        (&grace, &alias_lease),
        (&pinned, &alias_lease),
        (&lease, &lapsed_alias),
    ] {
        assert_eq!(
            classify(&[], &[], Some(record), Some(account)),
            ExistingPrivateNamespace::Conflict(ExistingNamespaceConflict::Inactive)
        );
    }
    // A still-executing physical dataspace is reported before any lease reuse or renewal.
    assert_eq!(
        classify(
            &[physical("cbsi")],
            &[],
            Some(&expiring),
            Some(&alias_lease)
        ),
        ExistingPrivateNamespace::Conflict(ExistingNamespaceConflict::PhysicalCatalog)
    );
    let retired = retirement("cbsi", &owner, 1);
    assert_eq!(
        classify(
            &[physical("cbsi")],
            std::slice::from_ref(&retired),
            Some(&lease),
            Some(&alias_lease)
        ),
        ExistingPrivateNamespace::Active {
            dataspace_expires_at_ms: now + year,
            account_alias_expires_at_ms: now + year,
            catalog: CatalogAdmission::Retired(retired),
        }
    );
    assert!(
        classify_existing_private_namespace(
            &selector,
            &owner,
            0,
            &[],
            &[],
            PARENT_HEIGHT,
            Some(&lease),
            &account_alias,
            Some(&alias_lease)
        )
        .is_err()
    );
}

#[test]
fn existing_namespace_inspection_does_not_dispatch_after_deadline_or_for_invalid_names() {
    let (_, key) = iroha_test_samples::gen_account_in("tests");
    let network = iroha_data_model::NetworkId::from_genesis_hash(
        iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(
            b"existing namespace deadline fixture",
        )),
    );
    let table = toml::toml! {
        chain = "existing-namespace-deadline"
        network_id = (network.to_string())
        torii_url = "https://unreachable.invalid/"
        [account]
        chain_discriminant = 753
        public_key = (key.public_key().to_string())
        private_key = (iroha_crypto::ExposedPrivateKey(key.private_key().clone()).to_string())
    };
    let config = Config::load_table("existing-namespace-tests.toml", table).unwrap();
    let error =
        inspect_existing_private_namespace(&config, "cbsi", "admin", Instant::now()).unwrap_err();
    assert!(error.to_string().contains("deadline expired"));
    for (alias, label) in [
        ("universal", "admin"),
        ("Cbsi", "admin"),
        ("cbsi", "admin@cbsi"),
    ] {
        assert!(
            inspect_existing_private_namespace(
                &config,
                alias,
                label,
                Instant::now() + Duration::from_secs(1)
            )
            .is_err()
        );
    }
}
