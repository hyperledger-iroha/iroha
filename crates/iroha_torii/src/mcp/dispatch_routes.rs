//! Lookup of the catalog descriptor that owns an internal MCP dispatch target.

use std::collections::{BTreeMap, HashMap};

use super::{
    CatalogHttpMethod, CatalogProjectionGroup, Method, RouteDescriptor, catalog_method,
    route_template_matches,
};

pub(super) struct DispatchRouteIndex {
    methods: BTreeMap<CatalogHttpMethod, MethodRoutes>,
}

#[derive(Default)]
struct MethodRoutes {
    exact: HashMap<&'static str, &'static RouteDescriptor>,
    by_prefix: HashMap<&'static str, Vec<Candidate>>,
    variable_prefix: Vec<Candidate>,
}

struct Candidate {
    order: usize,
    route: &'static RouteDescriptor,
}

/// Two segments distinguish route families such as `v1/accounts` and `v1/blocks`.
fn path_prefix(path: &str) -> &str {
    let path = path.trim_start_matches('/');
    path.match_indices('/')
        .nth(1)
        .map_or(path, |(end, _)| &path[..end])
}

impl DispatchRouteIndex {
    pub(super) fn new(groups: &[CatalogProjectionGroup]) -> Self {
        let mut methods = BTreeMap::new();
        for (order, route) in groups.iter().flat_map(|group| group.routes).enumerate() {
            let method: &mut MethodRoutes = methods.entry(route.method()).or_default();
            method.exact.entry(route.path()).or_insert(route);
            let prefix = path_prefix(route.path());
            let variable = prefix
                .split('/')
                .any(|segment| segment.starts_with('{') && segment.ends_with('}'));
            let candidates = if variable {
                &mut method.variable_prefix
            } else {
                method.by_prefix.entry(prefix).or_default()
            };
            candidates.push(Candidate { order, route });
        }
        Self { methods }
    }

    /// Look up the declared method and raw path template without expanding placeholders.
    pub(super) fn exact(&self, method: &Method, path: &str) -> Option<&'static RouteDescriptor> {
        self.methods
            .get(&catalog_method(method)?)?
            .exact
            .get(path)
            .copied()
    }

    pub(super) fn resolve(
        &self,
        method: &Method,
        path_and_query: &str,
    ) -> Result<&'static RouteDescriptor, String> {
        let method = catalog_method(method)
            .ok_or_else(|| format!("MCP dispatch method is not catalogable: {method}"))?;
        let path = path_and_query
            .split_once('?')
            .map_or(path_and_query, |(path, _)| path);
        let method_name = method.as_str();
        let unknown = || format!("MCP dispatch target is not cataloged: {method_name} {path}");
        let routes = self.methods.get(&method).ok_or_else(unknown)?;
        if let Some(route) = routes.exact.get(path) {
            return Ok(*route);
        }

        let prefix_routes = routes.by_prefix.get(path_prefix(path));
        let matches = |candidate: &&Candidate| route_template_matches(candidate.route.path(), path);
        let mut fixed = prefix_routes
            .into_iter()
            .flatten()
            .filter(matches)
            .peekable();
        let mut variable = routes.variable_prefix.iter().filter(matches).peekable();
        // Both candidate lists retain catalog order, including across projection groups.
        let mut ordered_matches = std::iter::from_fn(|| match (fixed.peek(), variable.peek()) {
            (Some(a), Some(b)) if b.order < a.order => variable.next(),
            (Some(_), _) => fixed.next(),
            _ => variable.next(),
        });
        let first = ordered_matches.next().ok_or_else(unknown)?.route;
        if let Some(second) = ordered_matches.next() {
            return Err(format!(
                "MCP dispatch target is ambiguous between `{}` and `{}`: {method_name} {path}",
                first.path(),
                second.route.path()
            ));
        }
        Ok(first)
    }
}
