#[test]
fn trigger_decl_builds_typed_metadata() {
    use iroha_data_model::account::AccountId;
    let authority_literal = sample_account_literal();
    let program = parse(&format!(
        r#"
        seiyaku C {{ permission RunTrigger;
            kotoage fn run() authorize(RunTrigger) {{}}
            trigger wake -> run {{
                on time pre_commit;
                repeats 2;
                authority "{authority_literal}";
                metadata {{ tag: "alpha"; count: 1; enabled: true; }}
            }}
        }}
        "#,
    ))
    .expect("parse trigger decl");
    let typed = analyze(&program).expect("analyze trigger decl");
    assert_eq!(typed.triggers.len(), 1);
    let trigger = &typed.triggers[0];
    assert_eq!(trigger.id.to_string(), "wake");
    assert!(matches!(trigger.filter, EventFilterBox::Time(_)));
    assert_eq!(trigger.repeats, Repeats::Exactly(2));
    assert_eq!(
        trigger.authority,
        Some(AccountId::parse_encoded(authority_literal.as_str()).expect("authority literal"),)
    );
    assert!(!trigger.metadata.is_empty());
}
analyze_error_code_cases! {
    trigger_metadata_json_parse_uses_json_literal_diagnostics:
    duplicate = include_str!( "../test_sources/trigger_metadata_json_parse_uses_json_literal_diagnostics_1.ko" ) => "E_JSON_DUPLICATE_KEY";
    malformed = include_str!( "../test_sources/trigger_metadata_json_parse_uses_json_literal_diagnostics_2.ko" ) => "E_JSON_LITERAL_INVALID";
}
#[test]
fn trigger_metadata_json_parse_obeys_the_canonical_call_contract() {
    let trigger_source = |value: &str| {
        format!(
            r#"
            seiyaku C {{ permission RunTrigger;
                kotoage fn run() authorize(RunTrigger) {{}}
                trigger wake -> run {{
                    on time pre_commit;
                    metadata {{ payload: {value}; }}
                }}
            }}
            "#,
        )
    };
    for value in [r#"Json::parse("{}")"#, r#"Json::parse(value: "{}")"#] {
        let program =
            parse(&trigger_source(value)).expect("canonical Json::parse metadata should parse");
        analyze(&program).unwrap_or_else(|error| {
            panic!("canonical trigger metadata `{value}` failed: {error:?}")
        });
    }
    for (value, code, message) in [
        (
            r#"Json::parse(raw: "{}")"#,
            "E_UNKNOWN_NAMED_ARGUMENT",
            "call `Json::parse` has no parameter named `raw`",
        ),
        (
            "Json::parse()",
            "E_MISSING_NAMED_ARGUMENT",
            "call `Json::parse` is missing required argument `value`",
        ),
        (
            r#"Json::parse("{}", "{}")"#,
            "K2003",
            "call `Json::parse` expects at most 1 arguments, got 2",
        ),
        (
            "Json::parse(dynamic)",
            "E_JSON_LITERAL_REQUIRED",
            JSON_LITERAL_REQUIRED_MESSAGE,
        ),
        (
            r#"json("{}")"#,
            "E_NON_CANONICAL_BUILTIN",
            "legacy or non-canonical builtin spelling `json` is not supported; use `Json::parse`",
        ),
    ] {
        let error = analyze_error(&trigger_source(value));
        assert_eq!(error.code, code, "{value}: {error:?}");
        assert_eq!(error.message, message, "{value}: {error:?}");
    }
}
#[test]
fn trigger_decl_supports_data_filter() {
    let program = parse(include_str!(
        "../test_sources/trigger_decl_supports_data_filter_1.ko"
    ))
    .expect("parse trigger decl");
    let typed = analyze(&program).expect("analyze trigger decl");
    let trigger = &typed.triggers[0];
    assert!(matches!(
        trigger.filter,
        EventFilterBox::Data(DataEventFilter::Any)
    ));
}
fn trigger_data_source(filter: &str) -> String {
    format!(
        "seiyaku C {{ permission RunTrigger;
            kotoage fn run() authorize(RunTrigger) {{}}
            trigger wake -> run {{ on data {filter} }}
        }}"
    )
}

#[test]
fn trigger_decl_supports_structured_asset_data_filter() {
    let asset_definition = AssetDefinitionId::derive_from_components(
        DomainId::try_new("wonderland", "universal").expect("domain"),
        "rose".parse().expect("name"),
    );
    let contract = trigger_data_source(&format!(
        r#"asset added {{
            asset_definition "{asset_definition}";
        }}"#
    ));
    let program = parse(&contract).expect("parse trigger decl");
    let typed = analyze(&program).expect("analyze trigger decl");
    let trigger = &typed.triggers[0];
    assert_eq!(
        trigger.filter,
        EventFilterBox::Data(DataEventFilter::Asset(
            AssetEventFilter::new()
                .for_events(AssetEventSet::Added)
                .for_asset_definition(asset_definition),
        ))
    );
}
#[test]
fn trigger_decl_supports_transfer_specific_asset_filter() {
    let source_literal = sample_account_literal();
    let source = AccountId::parse_encoded(source_literal.as_str()).expect("source account");
    let destination_literal = {
        let key_pair = iroha_crypto::KeyPair::try_random().expect("destination key");
        AccountId::new(key_pair.public_key().clone()).to_string()
    };
    let destination =
        AccountId::parse_encoded(destination_literal.as_str()).expect("destination account");
    let asset_definition = AssetDefinitionId::derive_from_components(
        DomainId::try_new("wonderland", "universal").expect("domain"),
        "rose".parse().expect("name"),
    );
    let contract = trigger_data_source(&format!(
        r#"asset transferred {{
            asset_definition "{asset_definition}";
            source_account "{source_literal}";
            destination_account "{destination_literal}";
        }}"#
    ));
    let program = parse(&contract).expect("parse transfer trigger");
    let typed = analyze(&program).expect("analyze transfer trigger");
    assert_eq!(
        typed.triggers[0].filter,
        EventFilterBox::Data(DataEventFilter::Asset(
            AssetEventFilter::new()
                .for_events(AssetEventSet::Transferred)
                .for_asset_definition(asset_definition)
                .for_transfer_source_account(source)
                .for_transfer_destination_account(destination),
        ))
    );
}
#[test]
fn trigger_decl_supports_structured_data_filters_for_core_families() {
    let account_literal = sample_account_literal();
    let account = AccountId::parse_encoded(account_literal.as_str()).expect("account");
    let peer_literal = "ed0120A98BAFB0663CE08D75EBD506FEC38A84E576A7C9B0897693ED4B04FD9EF2D18D";
    let peer: PeerId = peer_literal.parse().expect("peer");
    let domain: DomainId = DomainId::try_new("wonderland", "universal").expect("domain");
    let asset_definition = AssetDefinitionId::derive_from_components(
        DomainId::try_new("wonderland", "universal").expect("domain"),
        "rose".parse().expect("name"),
    );
    let asset = AssetId::new(asset_definition.clone(), account.clone());
    let asset_literal = asset.canonical_literal();
    let nft: NftId = "n0$wonderland.universal".parse().expect("nft");
    let rwa: RwaId = format!(
        "{}$wonderland.universal",
        iroha_crypto::Hash::prehashed([7; iroha_crypto::Hash::LENGTH])
    )
    .parse()
    .expect("rwa");
    let trigger_id: TriggerId = "wake".parse().expect("trigger");
    let role_id: RoleId = "auditor".parse().expect("role");
    let cases = [
        (
            trigger_data_source(&format!(r#"peer added {{ peer "{peer_literal}"; }}"#)),
            EventFilterBox::Data(DataEventFilter::Peer(
                PeerEventFilter::new()
                    .for_events(PeerEventSet::Added)
                    .for_peer(peer),
            )),
        ),
        (
            trigger_data_source(&format!(r#"domain created {{ domain "{domain}"; }}"#)),
            EventFilterBox::Data(DataEventFilter::Domain(
                DomainEventFilter::new()
                    .for_events(DomainEventSet::Created)
                    .for_domain(domain),
            )),
        ),
        (
            trigger_data_source(&format!(
                r#"account created {{
                    account "{account_literal}";
                }}"#
            )),
            EventFilterBox::Data(DataEventFilter::Account(
                AccountEventFilter::new()
                    .for_events(AccountEventSet::Created)
                    .for_account(account),
            )),
        ),
        (
            trigger_data_source(&format!(
                r#"asset added {{
                    asset "{asset_literal}";
                    asset_definition "{asset_definition}";
                }}"#
            )),
            EventFilterBox::Data(DataEventFilter::Asset(
                AssetEventFilter::new()
                    .for_events(AssetEventSet::Added)
                    .for_asset(asset)
                    .for_asset_definition(asset_definition.clone()),
            )),
        ),
        (
            trigger_data_source(&format!(
                r#"asset_definition created {{
                    asset_definition "{asset_definition}";
                }}"#
            )),
            EventFilterBox::Data(DataEventFilter::AssetDefinition(
                AssetDefinitionEventFilter::new()
                    .for_events(AssetDefinitionEventSet::Created)
                    .for_asset_definition(asset_definition),
            )),
        ),
        (
            trigger_data_source(&format!(r#"nft created {{ nft "{nft}"; }}"#)),
            EventFilterBox::Data(DataEventFilter::Nft(
                NftEventFilter::new()
                    .for_events(NftEventSet::Created)
                    .for_nft(nft),
            )),
        ),
        (
            trigger_data_source(&format!(r#"rwa created {{ rwa "{rwa}"; }}"#)),
            EventFilterBox::Data(DataEventFilter::Rwa(
                RwaEventFilter::new()
                    .for_events(RwaEventSet::Created)
                    .for_rwa(rwa),
            )),
        ),
        (
            trigger_data_source(&format!(r#"trigger created {{ trigger "{trigger_id}"; }}"#)),
            EventFilterBox::Data(DataEventFilter::Trigger(
                TriggerEventFilter::new()
                    .for_events(TriggerEventSet::Created)
                    .for_trigger(trigger_id),
            )),
        ),
        (
            trigger_data_source(&format!(r#"role created {{ role "{role_id}"; }}"#)),
            EventFilterBox::Data(DataEventFilter::Role(
                RoleEventFilter::new()
                    .for_events(RoleEventSet::Created)
                    .for_role(role_id),
            )),
        ),
        (
            include_str!("../test_sources/trigger_decl_supports_structured_data_filters_for_core_families_1.ko")
            .to_string(),
            EventFilterBox::Data(DataEventFilter::Configuration(
                ConfigurationEventFilter::new().for_events(ConfigurationEventSet::Changed),
            )),
        ),
        (
            include_str!("../test_sources/trigger_decl_supports_structured_data_filters_for_core_families_2.ko")
            .to_string(),
            EventFilterBox::Data(DataEventFilter::Executor(
                ExecutorEventFilter::new().for_events(ExecutorEventSet::Upgraded),
            )),
        ),
    ];
    for (src, expected_filter) in cases {
        let program = parse(&src).expect("parse trigger decl");
        let typed = analyze(&program).expect("analyze trigger decl");
        let trigger = &typed.triggers[0];
        assert_eq!(trigger.filter, expected_filter);
    }
}
#[test]
fn trigger_decl_supports_pipeline_filter() {
    use iroha_data_model::events::pipeline::{BlockEventFilter, BlockStatus};
    let program = parse(include_str!(
        "../test_sources/trigger_decl_supports_pipeline_filter_1.ko"
    ))
    .expect("parse trigger decl");
    let typed = analyze(&program).expect("analyze trigger decl");
    let trigger = &typed.triggers[0];
    assert_eq!(
        trigger.filter,
        EventFilterBox::Pipeline(PipelineEventFilterBox::Block(
            BlockEventFilter::new().for_status(BlockStatus::Approved),
        ))
    );
}
#[test]
fn trigger_decl_supports_pipeline_transaction_approved_filter() {
    use iroha_data_model::events::pipeline::{TransactionEventFilter, TransactionStatus};
    let program = parse(include_str!(
        "../test_sources/trigger_decl_supports_pipeline_transaction_approved_filter_1.ko"
    ))
    .expect("parse trigger decl");
    let typed = analyze(&program).expect("analyze trigger decl");
    let trigger = &typed.triggers[0];
    assert_eq!(
        trigger.filter,
        EventFilterBox::Pipeline(PipelineEventFilterBox::Transaction(
            TransactionEventFilter::new().for_status(TransactionStatus::Approved),
        ))
    );
}
#[test]
fn trigger_data_filters_report_the_first_invalid_part() {
    for (filter, code, detail) in [
        (
            r#"role unknown { other "x"; }"#,
            "E_TRIGGER_FILTER_UNSUPPORTED_EVENT",
            "unknown",
        ),
        (
            r#"role any { other "x"; role "bad role"; }"#,
            "E_TRIGGER_FILTER_UNSUPPORTED_MATCHER",
            "other",
        ),
        (
            r#"domain any { domain "bad domain"; domain "wonderland.universal"; }"#,
            "E_TRIGGER_FILTER_INVALID_LITERAL",
            "bad domain",
        ),
        (
            r#"role any { role "auditor"; role "bad role"; }"#,
            "E_TRIGGER_FILTER_DUPLICATE_MATCHER",
            "role",
        ),
        (
            r#"configuration changed { role "auditor"; }"#,
            "E_TRIGGER_FILTER_UNSUPPORTED_MATCHER",
            "role",
        ),
        (
            r#"executor upgraded { peer "bad peer"; }"#,
            "E_TRIGGER_FILTER_UNSUPPORTED_MATCHER",
            "peer",
        ),
    ] {
        let err = analyze_error(&trigger_data_source(filter));
        assert_eq!(err.code(), code, "{filter}");
        assert!(err.message().contains(detail), "{filter}: {err}");
    }
}

#[test]
fn trigger_transfer_matchers_distinguish_account_roles() {
    let account = sample_account_literal();
    for key in ["source_account", "destination_account"] {
        let duplicate = format!(r#"asset transferred {{ {key} "{account}"; {key} "bad"; }}"#);
        let err = analyze_error(&trigger_data_source(&duplicate));
        assert_eq!(err.code(), "E_TRIGGER_FILTER_DUPLICATE_MATCHER");
        assert!(err.message().contains(key), "{err}");

        let invalid = format!(r#"asset any {{ {key} "bad"; }}"#);
        let err = analyze_error(&trigger_data_source(&invalid));
        assert_eq!(err.code(), "E_TRIGGER_FILTER_INVALID_LITERAL");
        assert!(
            err.message().contains("invalid `account` matcher literal"),
            "{err}"
        );
    }
}

#[test]
fn trigger_any_event_preserves_the_selected_family() {
    let program = parse(&trigger_data_source("domain any {}")).expect("parse trigger");
    let typed = analyze(&program).expect("analyze trigger");
    assert_eq!(
        typed.triggers[0].filter,
        EventFilterBox::Data(DataEventFilter::Domain(
            DomainEventFilter::new().for_events(DomainEventSet::all())
        )),
    );
}

#[test]
fn trigger_decl_rejects_invalid_data_matcher_literal() {
    let program = parse(include_str!(
        "../test_sources/trigger_decl_rejects_invalid_data_matcher_literal_1.ko"
    ))
    .expect("parse trigger decl");
    let err = analyze(&program).expect_err("invalid matcher should error");
    assert!(
        err.message
            .contains("invalid `asset_definition` matcher literal")
    );
}
#[test]
fn trigger_decl_rejects_duplicate_data_matchers() {
    let asset_definition = AssetDefinitionId::derive_from_components(
        DomainId::try_new("wonderland", "universal").expect("domain"),
        "rose".parse().expect("name"),
    );
    let contract = trigger_data_source(&format!(
        r#"asset added {{
            asset_definition "{asset_definition}";
            asset_definition "{asset_definition}";
        }}"#
    ));
    let program = parse(&contract).expect("parse trigger decl");
    let err = analyze(&program).expect_err("duplicate matcher should error");
    assert!(err.message.contains("duplicate `asset_definition` matcher"));
}
analyze_reject_contains_tests! { trigger_decl_rejects_invalid_authority: include_str!( "../test_sources/trigger_decl_rejects_invalid_authority_1.ko" ) => "parse trigger decl", err = "invalid authority should error", "invalid trigger authority"; }
#[test]
fn trigger_decl_accepts_canonical_domainless_authority() {
    let authority = sample_account_literal();
    let program = parse(&format!(
        r#"
        seiyaku C {{ permission RunTrigger;
            kotoage fn run() authorize(RunTrigger) {{}}
            trigger wake -> run {{
                on time pre_commit;
                authority "{authority}";
            }}
        }}
        "#,
    ))
    .expect("parse trigger declaration");
    let typed = analyze(&program).expect("canonical domainless authority must type-check");
    assert_eq!(
        typed.triggers[0]
            .authority
            .as_ref()
            .expect("typed trigger authority")
            .to_string(),
        authority,
    );
}
analyze_reject_contains_tests! { trigger_decl_requires_kotoage_entrypoint: include_str!( "../test_sources/trigger_decl_requires_kotoage_entrypoint_1.ko" ) => "parse trigger decl", err = "non-kotoage target should error", "`kotoage`/`言挙げ` function"; }
#[test]
fn trigger_decl_cannot_target_lifecycle_entrypoints_through_constructed_ast() {
    for lifecycle in ["hajimari", "kaizen"] {
        let mut program = parse(
            include_str!("../test_sources/trigger_decl_cannot_target_lifecycle_entrypoints_through_constructed_ast_1.ko"),
        )
        .expect("parse valid trigger declaration");
        let trigger = program
            .items
            .iter_mut()
            .find_map(|item| match item {
                Item::Trigger(trigger) => Some(trigger),
                _ => None,
            })
            .expect("trigger declaration");
        trigger.call.entrypoint = lifecycle.to_owned();
        let error =
            analyze(&program).expect_err("lifecycle entrypoints must never be trigger callbacks");
        assert!(
            error
                .message
                .contains("must call a `kotoage`/`言挙げ` function"),
            "unexpected {lifecycle} callback error: {error:?}"
        );
    }
}
#[test]
fn semantic_analysis_defends_against_lifecycle_permission_hints() {
    let mut program = parse("seiyaku Demo { hajimari() {} }").expect("parse hajimari");
    let Item::Function(hajimari) = &mut program.items[0] else {
        panic!("expected hajimari")
    };
    hajimari.modifiers.authorization = Some("SourceOwnedPermission".to_owned());
    let error = analyze(&program).expect_err("lifecycle permission must be rejected");
    assert!(
        error
            .message
            .contains("lifecycle authorization is runtime-defined")
    );
}

#[test]
fn trigger_event_families_require_parameterless_local_callbacks() {
    for filter in [
        "time pre_commit",
        "time schedule(start_ms: 0, period_ms: 1_000)",
        "data any",
        "data asset added {}",
        "pipeline transaction approved",
        "pipeline block approved",
    ] {
        let source = format!(
            "seiyaku Callback {{ kotoage fn run(int amount) authorize(anyone) {{}} trigger wake -> run {{ on {filter}; }} }}"
        );
        let error = analyze_error(&source);
        assert_eq!(
            error.code, "E_TRIGGER_CALLBACK_PARAMETERS",
            "{filter}: {error:?}"
        );
        let accepted = source.replace("run(int amount)", "run()");
        analyze(&parse(&accepted).unwrap()).unwrap_or_else(|error| panic!("{filter}: {error:?}"));
    }
}
#[test]
fn execute_trigger_callbacks_accept_typed_public_parameters() {
    let source = "seiyaku Callback { kotoage fn run(int amount, Name recipient) authorize(anyone) {} trigger wake -> run { on execute trigger wake; } }";
    let typed = analyze(&parse(source).unwrap())
        .expect("execute event supplies explicit callback arguments");
    assert_eq!(typed.triggers.len(), 1);
    let TypedItem::Function(function) = &typed.items[0];
    assert_eq!(
        function
            .param_types
            .iter()
            .map(|parameter| &parameter.ty)
            .collect::<Vec<_>>(),
        vec![&Type::Int, &Type::Name]
    );
}
#[test]
fn trigger_callback_checks_cannot_be_bypassed_by_constructed_targets() {
    for (target, code) in [
        ("missing", "K2002"),
        ("private", "E_TRIGGER_TARGET_KIND"),
        ("inspect", "E_TRIGGER_VIEW_TARGET"),
        ("dependency::run", "E_TRIGGER_TARGET_NAMESPACE"),
    ] {
        let mut program = parse("seiyaku Callback { kotoage fn run() authorize(anyone) {} fn private() {} view fn inspect() authorize(anyone) {} trigger wake -> run { on time pre_commit; } }").unwrap();
        let trigger = program
            .items
            .iter_mut()
            .find_map(|item| {
                if let Item::Trigger(trigger) = item {
                    Some(trigger)
                } else {
                    None
                }
            })
            .unwrap();
        trigger.call.entrypoint = target.into();
        let error = analyze(&program).expect_err("invalid callback target");
        assert_eq!(error.code, code, "{target}: {error:?}");
    }
}
#[test]
fn trigger_schedules_accept_exact_labelled_integer_constant_expressions() {
    let source = "seiyaku Clock { const int START = 1_000; const int PERIOD = 60 * 1_000; kotoage fn run() authorize(anyone) {} trigger wake -> run { on time schedule(start_ms: START + 500, period_ms: PERIOD); } }";
    let typed = analyze(&parse(source).unwrap()).expect("constant schedule");
    assert_eq!(
        typed.triggers[0].filter,
        EventFilterBox::Time(TimeEventFilter(ExecutionTime::Schedule(Schedule {
            start_ms: 1500,
            period_ms: Some(60_000)
        })))
    );
    let once = source.replace("START + 500, period_ms: PERIOD", "0");
    let typed = analyze(&parse(&once).unwrap()).expect("one shot schedule");
    assert_eq!(
        typed.triggers[0].filter,
        EventFilterBox::Time(TimeEventFilter(ExecutionTime::Schedule(Schedule {
            start_ms: 0,
            period_ms: None
        })))
    );
}
#[test]
fn trigger_schedule_rejects_dynamic_negative_overflow_and_zero_period() {
    for (arguments, code) in [
        (
            "start_ms: context::block_height()",
            "E_TRIGGER_SCHEDULE_CONSTANT",
        ),
        ("start_ms: true", "E_TRIGGER_SCHEDULE_CONSTANT"),
        ("start_ms: -1", "E_TRIGGER_SCHEDULE_START"),
        ("start_ms: 18446744073709551616", "E_TRIGGER_SCHEDULE_START"),
        ("start_ms: 0, period_ms: 0", "E_TRIGGER_SCHEDULE_PERIOD"),
        ("start_ms: 0, period_ms: -1", "E_TRIGGER_SCHEDULE_PERIOD"),
    ] {
        let source = format!(
            "seiyaku Clock {{ kotoage fn run() authorize(anyone) {{}} trigger wake -> run {{ on time schedule({arguments}); }} }}"
        );
        let error = analyze_error(&source);
        assert_eq!(error.code, code, "{arguments}: {error:?}");
    }
}
