/// Return the explicit MCP decision for a cataloged method/path pair.
///
/// `None` means the operation is not represented by one of `groups`. Callers
/// which generate tools must treat that as deny: `OpenAPI` presence alone is not
/// authorization to expose a route through MCP.
fn catalog_mcp_projection_decision(
    groups: &[CatalogProjectionGroup],
    method: &Method,
    path: &str,
) -> Option<bool> {
    catalog_projection_decision(groups, method, path, CatalogProjection::Mcp)
}

fn catalog_projection_decision(
    groups: &[CatalogProjectionGroup],
    method: &Method,
    path: &str,
    projection: CatalogProjection,
) -> Option<bool> {
    let method = catalog_method(method)?;
    for group in groups {
        // The validated catalog contains at most one descriptor per method and path.
        if let Some(route) = group
            .routes
            .iter()
            .find(|route| route.method() == method && route.path() == path)
        {
            return Some(route.is_in_projection(projection, group.enabled_features));
        }
    }
    None
}

fn catalog_route_mounted_decision(
    groups: &[CatalogProjectionGroup],
    method: &Method,
    path: &str,
) -> Option<bool> {
    catalog_projection_decision(groups, method, path, CatalogProjection::Mounted)
}

fn tool_requires_catalog_mcp_projection(name: &str) -> bool {
    name.starts_with("torii.")
}

fn retain_catalog_mcp_tools(tools: &mut Vec<ToolSpec>, groups: &[CatalogProjectionGroup]) {
    tools.retain(|tool| {
        let ToolBacking::Route {
            method,
            path_template,
            ..
        } = tool.backing()
        else {
            return true;
        };
        if tool_requires_catalog_mcp_projection(&tool.name) {
            return catalog_mcp_projection_decision(groups, method, path_template) == Some(true);
        }
        catalog_route_mounted_decision(groups, method, path_template).unwrap_or(true)
    });
}

#[test]
fn catalog_projection_decision_matches_the_full_mcp_projection() {
    let routes = route_catalog::CATALOGED_ROUTES;
    let catalog = RouteCatalog::new(routes);
    catalog.validate().expect("unique method and path pairs");
    for enabled_features in [
        EnabledFeatures::none(),
        EnabledFeatures::new(COMPILED_CATALOG_FEATURES),
        EnabledFeatures::new(&["app_api", "profiling", "schema", "telemetry", "connect"]),
    ] {
        let groups = [CatalogProjectionGroup {
            routes,
            enabled_features,
        }];
        let projected = catalog.project(CatalogProjection::Mcp, enabled_features);
        let mounted = catalog.project(CatalogProjection::Mounted, enabled_features);
        for route in routes {
            let method = Method::from_bytes(route.method().as_str().as_bytes()).unwrap();
            let expected =
                (route.method() != CatalogHttpMethod::Any).then(|| projected.contains(&route));
            assert_eq!(
                catalog_mcp_projection_decision(&groups, &method, route.path()),
                expected,
                "{}",
                route.stable_route_id()
            );
            assert_eq!(
                catalog_route_mounted_decision(&groups, &method, route.path()),
                (route.method() != CatalogHttpMethod::Any).then(|| mounted.contains(&route)),
                "{}",
                route.stable_route_id()
            );
        }
    }
}
