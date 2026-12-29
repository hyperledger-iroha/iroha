// App-API query adapter filter regressions.

#[cfg(all(test, feature = "app_api"))]
mod adapter_filter_tests {
    use super::*;
    #[cfg(feature = "app_api")]
    use crate::filter::FieldPath;
    use crate::{json_array, json_object, json_value};
    #[cfg(feature = "app_api")]
    use iroha_core::{kura::Kura, query::store::LiveQueryStore, state::World};
    fn obj(pairs: Vec<(&'static str, Value)>) -> Value {
        json_object(pairs)
    }
    fn arr(values: Vec<Value>) -> Value {
        json_array(values)
    }
    fn val<T: json::JsonSerialize + ?Sized>(value: &T) -> Value {
        json_value(value)
    }
    routing_logical_case_v2!(plain; #[test] routing_case_v2_0428, "accounts_filter_adapter_accepts_id_eq_and_rejects_lt", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "e4390a2edfc690e854c487ad59cb20e8eda6504d4f59a08303684ece53516a5f", "7ab0ba249e983c8066907d6fe9c810bc890ce6f36836aa1de3703b4eae98ca45" => { let ok = obj(vec![ ("op", val("eq")), ( "args", arr(vec![ val("id"), val("sorauﾛ1NﾗhBUd2BﾂｦﾄiﾔﾆﾂﾇKSﾃaﾘﾒﾓQﾗrﾒoﾘﾅnｳﾘbQｳQJﾆLJ5HSE"), ]), ), ]); let expr: FilterExpr = norito::json::value::from_value(ok).unwrap(); crate::filter::validate_filter(&expr).unwrap(); #[cfg(feature = "app_api")] validate_accounts_filter_adapter(&expr).unwrap(); let bad = obj(vec![ ("op", val("lt")), ("args", arr(vec![val("id"), val(&5u64)])), ]); let expr2: FilterExpr = norito::json::value::from_value(bad).unwrap(); crate::filter::validate_filter(&expr2).unwrap(); #[cfg(feature = "app_api")] assert!(validate_accounts_filter_adapter(&expr2).is_err()); });
    routing_logical_case_v2!(plain; #[test] routing_case_v2_0429, "defs_filter_adapter_accepts_in_and_rejects_numeric", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f4dfeb4103333f589fde3e29b5798a26aef019f98dd6619d2a9bc8a1d112611a", "b4433bd207f97f00bc545991fcc8da137a97596fd504c94501353e335e100d85" => { let ok = obj(vec![ ("op", val("in")), ( "args", arr(vec![ val("id"), arr(vec![ val(&test_asset_definition_literal_from_hex( "550e8400e29b41d4a7164466554400dd", )), val(&test_asset_definition_literal_from_hex( "550e8400e29b41d4a7164466554400ee", )), ]), ]), ), ]); let expr: FilterExpr = norito::json::value::from_value(ok).unwrap(); crate::filter::validate_filter(&expr).unwrap(); #[cfg(feature = "app_api")] validate_defs_filter_adapter(&expr).unwrap(); let bad = obj(vec![ ("op", val("gte")), ("args", arr(vec![val("id"), val(&1u64)])), ]); let expr2: FilterExpr = norito::json::value::from_value(bad).unwrap(); crate::filter::validate_filter(&expr2).unwrap(); #[cfg(feature = "app_api")] assert!(validate_defs_filter_adapter(&expr2).is_err()); });
    routing_logical_case_v2!(plain; #[cfg(feature = "app_api")] #[test] routing_case_v2_0430, "defs_filter_adapter_accepts_name_alias_and_metadata_nullability", "7b90ee103a29a421073fa19c7c1d85f27e926c8740374847a44eedfe8be809b0", "7f7df46e12a55054be377ec1ddce3a7fecec1b3521def8e8c050691ab7d659e5", "95ca3a209cd8efdf240e658bfffad608d3822357fea45172c08c4525842b7203" => { let name_eq = FilterExpr::Eq(FieldPath("name".into()), Value::from("CBDC")); validate_defs_filter_adapter(&name_eq).unwrap(); let alias_null = FilterExpr::IsNull(FieldPath("alias".into())); validate_defs_filter_adapter(&alias_null).unwrap(); let alias_binding_status = FilterExpr::Eq( FieldPath("alias_binding.status".into()), Value::from("leased_grace"), ); validate_defs_filter_adapter(&alias_binding_status).unwrap(); let alias_binding_bound_at = FilterExpr::Gt( FieldPath("alias_binding.bound_at_ms".into()), Value::from(10_u64), ); validate_defs_filter_adapter(&alias_binding_bound_at).unwrap(); let metadata_lt = FilterExpr::Lt(FieldPath("metadata.rank".into()), Value::from(2_u64)); validate_defs_filter_adapter(&metadata_lt).unwrap(); let bad = FilterExpr::IsNull(FieldPath("name".into())); assert!(validate_defs_filter_adapter(&bad).is_err()); let bad_alias_binding = FilterExpr::Eq( FieldPath("alias_binding.bound_at_ms".into()), Value::from("10"), ); assert!(validate_defs_filter_adapter(&bad_alias_binding).is_err()); });
    #[cfg(feature = "app_api")]
    #[test]
    fn defs_filter_projection_matches_name_alias_and_metadata_passthrough() {
        let authority = AccountId::new(
            checked_routing_fixture_keypair(
                0xF2,
                Algorithm::Ed25519,
                "derive asset-definition projection authority fixture key",
            )
            .public_key()
            .clone(),
        );
        let definition = AssetDefinition::numeric(
            AssetDefinitionId::derive_from_components(
                DomainId::try_new("issuer", "universal").unwrap(),
                "cbdc".parse().unwrap(),
            ),
            "CBDC".to_owned(),
            iroha_data_model::asset::AssetBalancePolicy::Global,
            None,
        )
        .build(&authority);
        let item = AssetDefinitionListItem {
            definition,
            id: "66owaQmAQMuHxPzxUN3bqZ6FJfDa".to_owned(),
            name: "CBDC".to_owned(),
            alias: Some("CBDC#centralbank".to_owned()),
            alias_binding: Some(AssetAliasBindingDto {
                alias: "CBDC#centralbank".to_owned(),
                status: "leased_grace".to_owned(),
                lease_expiry_ms: Some(100),
                grace_until_ms: Some(200),
                bound_at_ms: 50,
            }),
        };
        assert!(asset_definition_filter_projection(
            &FilterExpr::Eq(FieldPath("name".into()), Value::from("CBDC")),
            &item,
        ));
        assert!(asset_definition_filter_projection(
            &FilterExpr::Eq(FieldPath("alias".into()), Value::from("CBDC#centralbank"),),
            &item,
        ));
        assert!(asset_definition_filter_projection(
            &FilterExpr::Eq(
                FieldPath("alias_binding.status".into()),
                Value::from("leased_grace"),
            ),
            &item,
        ));
        assert!(asset_definition_filter_projection(
            &FilterExpr::Gt(
                FieldPath("alias_binding.bound_at_ms".into()),
                Value::from(10_u64)
            ),
            &item,
        ));
        assert!(asset_definition_filter_projection(
            &FilterExpr::Exists(FieldPath("metadata.rank".into())),
            &item,
        ));
        assert!(asset_definition_filter_projection(
            &FilterExpr::Lt(FieldPath("metadata.rank".into()), Value::from(2_u64)),
            &item,
        ));
        assert!(!asset_definition_filter_projection(
            &FilterExpr::IsNull(FieldPath("alias".into())),
            &item,
        ));
        assert!(!asset_definition_filter_projection(
            &FilterExpr::IsNull(FieldPath("alias_binding.status".into())),
            &item,
        ));
    }
    routing_logical_case_v2!(plain; #[test] routing_case_v2_0431, "nfts_filter_adapter_accepts_exists_and_rejects_is_null", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "cfb6a1b93bd2ebb8321af5f60a12da5a1526e05882fd7bb66af971e8c63d69f9", "9ca6989032dc7377d94e644bd8db8665c5590a9054983e9effef73227c1a2565" => { let ok = obj(vec![("op", val("exists")), ("args", val("id"))]); let expr: FilterExpr = norito::json::value::from_value(ok).unwrap(); crate::filter::validate_filter(&expr).unwrap(); #[cfg(feature = "app_api")] validate_nfts_filter_adapter(&expr).unwrap(); let bad = obj(vec![("op", val("is_null")), ("args", val("id"))]); let expr2: FilterExpr = norito::json::value::from_value(bad).unwrap(); crate::filter::validate_filter(&expr2).unwrap(); #[cfg(feature = "app_api")] assert!(validate_nfts_filter_adapter(&expr2).is_err()); });
    routing_logical_case_v2!(plain; #[test] routing_case_v2_0432, "rwas_filter_adapter_accepts_exists_and_rejects_is_null", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "0e7883591436c05db3082b36ce0f2d101feef85f41384b9d5da38ea8c7d7e863", "8e0f9eb16639d374b2b7d5e66d85b3507a010899478556d31e662b84df98c2de" => { let ok = obj(vec![("op", val("exists")), ("args", val("id"))]); let expr: FilterExpr = norito::json::value::from_value(ok).unwrap(); crate::filter::validate_filter(&expr).unwrap(); #[cfg(feature = "app_api")] validate_rwas_filter_adapter(&expr).unwrap(); let bad = obj(vec![("op", val("is_null")), ("args", val("id"))]); let expr2: FilterExpr = norito::json::value::from_value(bad).unwrap(); crate::filter::validate_filter(&expr2).unwrap(); #[cfg(feature = "app_api")] assert!(validate_rwas_filter_adapter(&expr2).is_err()); });
    routing_logical_case_v2!(plain; #[cfg(feature = "app_api")] #[test] routing_case_v2_0433, "asset_holder_filter_adapter_accepts_asset_and_scope_eq", "7b90ee103a29a421073fa19c7c1d85f27e926c8740374847a44eedfe8be809b0", "17f63f047f9432f8fcaa2e0e8bf3b3ec234ca191adf295bc7c5d5ad387181366", "9942b9f46e7a7cf8ca6e69d41c01d0d23966930a3c5e28d022b31ad9e5f17df2" => { use iroha_test_samples::ALICE_ID; let asset_def = AssetDefinitionId::derive_from_components( DomainId::try_new("issuer", "universal").unwrap(), "cbdc".parse().unwrap(), ); let expr = FilterExpr::Eq( FieldPath("asset".into()), Value::from(asset_def.to_string()), ); validate_holders_filter_adapter(&expr).unwrap(); let scope_expr = FilterExpr::Eq(FieldPath("scope".into()), Value::from("global")); validate_holders_filter_adapter(&scope_expr).unwrap(); let bad = FilterExpr::Eq(FieldPath("asset".into()), Value::from("not-an-asset")); assert!(validate_holders_filter_adapter(&bad).is_err()); });
    routing_logical_case_v2!(plain; #[cfg(feature = "app_api")] #[test] routing_case_v2_0434, "asset_holder_filter_matches_asset_and_scope", "7b90ee103a29a421073fa19c7c1d85f27e926c8740374847a44eedfe8be809b0", "0b9659c6bcc83bcbd492ea7b567e28dcdd2925b75fad27489a4a13962262cb8c", "14b0b056680165e5cad2bb3c0cb175706f342448b776e907c425e0f1324499fe" => { use iroha_test_samples::ALICE_ID; let asset_def = AssetDefinitionId::derive_from_components( DomainId::try_new("issuer", "universal").unwrap(), "cbdc".parse().unwrap(), ); let item = AssetHolderListItem { account_id: ALICE_ID.clone(), canonical_id: ALICE_ID.to_string(), asset: asset_def.to_string(), asset_alias: Some("cbdc#issuer.main".to_owned()), scope: "global".to_owned(), quantity: iroha_primitives::numeric::Quantity::from(10_u32), primary_alias: PrimaryAliasProjection::default(), }; let expr = FilterExpr::Eq( FieldPath("asset".into()), Value::from(asset_def.to_string()), ); assert!(filter_asset_holder_item(&expr, &item)); let scope_expr = FilterExpr::Eq(FieldPath("scope".into()), Value::from("global")); assert!(filter_asset_holder_item(&scope_expr, &item)); let other_def = AssetDefinitionId::derive_from_components( DomainId::try_new("issuer", "universal").unwrap(), "usd".parse().unwrap(), ); let expr2 = FilterExpr::Eq( FieldPath("asset".into()), Value::from(other_def.to_string()), ); assert!(!filter_asset_holder_item(&expr2, &item)); });
    routing_logical_case_v2!(plain; #[test] routing_case_v2_0435, "sort_spec_parser_parses_keys_and_orders", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "43fe329dd6f8e4dc869485050a22f6742cc7eef4effcc75992569c105b1912d6", "41c6a38dd2e363c9fe278aaac7428c8294bc8cd549b1e8617f3eb0279c41108a" => { let spec = "metadata.display_name:desc,id:asc,unknown"; #[cfg(feature = "app_api")] let parsed = parse_sort_spec(spec); #[cfg(feature = "app_api")] { assert_eq!(parsed.len(), 3); assert_eq!(parsed[0].key.0, "metadata.display_name"); assert!(matches!(parsed[0].order, crate::filter::Order::Desc)); assert_eq!(parsed[1].key.0, "id"); assert!(matches!(parsed[1].order, crate::filter::Order::Asc)); assert_eq!(parsed[2].key.0, "unknown"); } });
}
