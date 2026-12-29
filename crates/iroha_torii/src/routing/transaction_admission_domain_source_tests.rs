#[cfg(test)]
mod transaction_admission_domain_source_tests {
    fn function_signature<'a>(source: &'a str, name: &str) -> &'a str {
        let marker = format!("fn {name}(");
        let start = source
            .find(&marker)
            .unwrap_or_else(|| panic!("missing Torii function `{name}`"));
        let signature = &source[start..];
        let end = signature
            .find(") ->")
            .unwrap_or_else(|| panic!("missing signature terminator for `{name}`"));
        &signature[..=end]
    }

    routing_logical_case_v2!(plain; #[test] routing_case_v2_0457, "ordinary_transaction_admission_has_no_chain_id_parameter_axis", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "0e41ee5781d69d499e4a962bec20f2eb17245d9b6c7303d7c4c6572dc1fe66b1", "a0e748b61bb12246d1d5722ca95a5d039f1c4a511e617e71da744c02faccf7f4" => { let source = include_str!("../routing.rs"); let network_scoped_functions = [ "handle_transaction_inner_sync", "handle_transaction_inner", "handle_transaction", "handle_transaction_with_metrics", "handle_transaction_with_metrics_and_routing_plan", "handle_transaction_with_metrics_and_routing_plan_sync", "submit_contract_call_request", "handle_post_contract_call", "handle_post_contract_call_multisig_propose", "handle_post_contract_call_multisig_approve", "handle_post_multisig_cancel", "handle_post_multisig_propose", "handle_post_multisig_approve", "execute_account_recovery_mutation", "handle_post_account_recovery_policy_set", "handle_post_account_recovery_propose", "handle_post_account_recovery_approve", "handle_post_account_recovery_finalize", "handle_post_vk_register", "handle_post_vk_update", "handle_post_contract_alias_set", "handle_post_sorafs_register_manifest", "handle_post_sorafs_register_capacity_declaration", "handle_post_sorafs_record_capacity_telemetry", "handle_post_space_directory_manifest_publish", "handle_post_space_directory_manifest_revoke", "handle_post_v1_subscription_plan", "handle_post_v1_subscription_usage", ]; for name in network_scoped_functions { let signature = function_signature(source, name); assert!( !signature.contains("ChainId"), "`{name}` must derive transaction security domains from CoreState NetworkId: {signature}" ); } let dead_underscore_parameter = source.lines().find(|line| { let line = line.trim_start(); line.starts_with("_chain_id:") && line.contains("Arc<ChainId>") }); assert!( dead_underscore_parameter.is_none(), "dead underscore-prefixed ChainId parameter returned: {dead_underscore_parameter:?}" ); });
}
