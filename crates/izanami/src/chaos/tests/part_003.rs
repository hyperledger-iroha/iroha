#[test]
fn nexus_profile_keeps_da_out_of_node_local_sumeragi_config() -> Result<()> {
    init_instruction_registry();
    let nexus = NexusProfile::sora_defaults()?;
    let config = stable_chaos_config(4, 23, Some(nexus.clone()));
    let Some(network) = build_network_for_test(prepared_network_builder(&config)?)? else {
        return Ok(());
    };

    let layers: Vec<_> = network.config_layers().collect();
    assert!(
        layers.len() >= 2,
        "expected base layer plus nexus config layer"
    );
    let has_nexus_layer = layers.iter().any(|layer| {
        layer
            .as_ref()
            .get("nexus")
            .and_then(toml::Value::as_table)
            .and_then(|table| table.get("enabled"))
            .and_then(toml::Value::as_bool)
            .unwrap_or(false)
    });
    assert!(has_nexus_layer, "nexus config layer must be attached");
    assert!(
        layers.iter().all(|layer| {
            layer
                .as_ref()
                .get("sumeragi")
                .and_then(toml::Value::as_table)
                .is_none_or(|sumeragi| {
                    !sumeragi.contains_key("da")
                        && !sumeragi.contains_key("consensus_mode")
                        && !sumeragi.contains_key("advanced")
                        && !sumeragi.contains_key("recovery")
                })
        }),
        "DA and consensus mode must come from signed genesis, not local Sumeragi config"
    );
    let lane_catalog = layers.iter().find_map(|layer| {
        layer
            .as_ref()
            .get("nexus")
            .and_then(toml::Value::as_table)
            .and_then(|table| table.get("lane_catalog"))
            .and_then(toml::Value::as_array)
    });
    let Some(lane_catalog) = lane_catalog else {
        return Err(eyre!("expected nexus lane_catalog in config layer"));
    };
    let missing_metadata = lane_catalog.iter().any(|entry| {
        entry
            .as_table()
            .and_then(|table| table.get("metadata"))
            .and_then(toml::Value::as_table)
            .is_none()
    });
    assert!(
        !missing_metadata,
        "nexus lane_catalog entries must include metadata"
    );

    Ok(())
}
