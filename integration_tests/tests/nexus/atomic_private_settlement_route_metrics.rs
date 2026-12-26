//! Server time and refusals per route, from every validator's own request metrics.
//!
//! A scrape before and after a run separates upload, availability, audit, phase and
//! finality handlers, and counts each refusal by its public code. Route templates, statuses
//! and error codes come from the route catalog. No request value can appear here.

use super::*;

const COUNT: &str = "torii_http_request_duration_seconds_count";
const SUM: &str = "torii_http_request_duration_seconds_sum";
const OUTCOMES: &str = "torii_http_requests_total";

/// Totals over all validators since they started.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in super::super) struct RouteMetrics {
    /// Requests and seconds in the handler, including its admission queue.
    time: BTreeMap<String, (f64, f64)>,
    /// Requests per route, error status and error code.
    refused: BTreeMap<(String, String, String), f64>,
}

/// Split one exposition line into its name, labels and value. Label values can hold
/// spaces, braces and escaped quotes.
fn sample(line: &str) -> Option<(&str, BTreeMap<String, String>, f64)> {
    let (series, value) = line.trim().rsplit_once(' ')?;
    let value = value.parse().ok()?;
    let Some((name, labels)) = series.split_once('{') else {
        return Some((series, BTreeMap::new(), value));
    };
    let mut rest = labels.strip_suffix('}')?;
    let mut labels = BTreeMap::new();
    while !rest.is_empty() {
        let (label, tail) = rest.split_once("=\"")?;
        let mut text = String::new();
        let mut characters = tail.char_indices();
        let end = loop {
            match characters.next()? {
                (end, '"') => break end,
                (_, '\\') => match characters.next()?.1 {
                    'n' => text.push('\n'),
                    escaped => text.push(escaped),
                },
                (_, character) => text.push(character),
            }
        };
        labels.insert(label.to_owned(), text);
        rest = &tail[end + 1..];
        rest = match rest.strip_prefix(',') {
            Some(next) => next,
            None if rest.is_empty() => rest,
            None => return None,
        };
    }
    Some((name, labels, value))
}

impl RouteMetrics {
    /// Read every running validator once.
    #[cfg(feature = "atomic-private-settlement-smoke")]
    pub(in super::super) fn read(
        network: &Network,
        runtime: &tokio::runtime::Runtime,
    ) -> Result<Self> {
        let mut total = Self::default();
        for peer in network.all_peers() {
            let url = peer.client().client().endpoint().join("metrics")?;
            let text = runtime.block_on(async {
                let response = reqwest::get(url).await?.error_for_status()?;
                response.text().await
            });
            total.add(&text.wrap_err("read validator request metrics")?)?;
        }
        Ok(total)
    }

    fn add(&mut self, exposition: &str) -> Result<()> {
        for line in exposition.lines() {
            let Some(name) = [COUNT, SUM, OUTCOMES]
                .into_iter()
                .find(|name| line.starts_with(name))
            else {
                continue;
            };
            let (found, mut labels, value) =
                sample(line).ok_or_else(|| eyre!("invalid request metric"))?;
            if found != name {
                continue;
            }
            let mut take = |label: &str| {
                labels
                    .remove(label)
                    .ok_or_else(|| eyre!("a request metric has no {label}"))
            };
            let route = format!("{} {}", take("method")?, take("route_template")?);
            if name == OUTCOMES {
                let status = take("status")?;
                if !status.starts_with('2') {
                    let key = (route, status, take("error_code")?);
                    *self.refused.entry(key).or_default() += value;
                }
                continue;
            }
            let (requests, seconds) = self.time.entry(route).or_default();
            *if name == COUNT { requests } else { seconds } += value;
        }
        Ok(())
    }

    /// What happened after `earlier`. A counter that went back means that a validator
    /// restarted, and its requests before that are lost.
    pub(in super::super) fn since(&self, earlier: &Self) -> Result<Self> {
        let mut time = self.time.clone();
        for (route, before) in &earlier.time {
            let after = time
                .get_mut(route)
                .filter(|after| after.0 >= before.0 && after.1 >= before.1)
                .ok_or_else(|| eyre!("a validator restarted between two metric reads"))?;
            after.0 -= before.0;
            after.1 -= before.1;
        }
        let mut refused = self.refused.clone();
        for (route, before) in &earlier.refused {
            *refused
                .get_mut(route)
                .filter(|after| **after >= *before)
                .ok_or_else(|| eyre!("a validator restarted between two metric reads"))? -= before;
        }
        time.retain(|_, (requests, _)| *requests > 0.0);
        refused.retain(|_, requests| *requests > 0.0);
        Ok(Self { time, refused })
    }

    /// One line per route and per refusal, in the order of their total server time.
    pub(in super::super) fn report(&self, case: &str) -> Vec<String> {
        let mut time = self.time.iter().collect::<Vec<_>>();
        time.sort_by(|a, b| b.1.1.total_cmp(&a.1.1));
        let routes = time.into_iter().map(|(route, (requests, seconds))| {
            format!(
                "APS_ROUTE_TIME_V1 case={case} requests={requests} total_ms={:.3} mean_ms={:.3} route={route}",
                seconds * 1000.0,
                seconds * 1000.0 / requests,
            )
        });
        let refusals = self.refused.iter().map(|((route, status, code), requests)| {
            format!(
                "APS_ROUTE_REFUSAL_V1 case={case} requests={requests} status={status} code={code} route={route}"
            )
        });
        routes.chain(refusals).collect()
    }
}

#[cfg(test)]
fn exposition(prepares: u32, seconds: f64, busy: u32) -> String {
    let labels = |method: &str, route: &str| {
        format!(
            "content_type=\"application/json; charset=utf-8\",method=\"{method}\",representation=\"norito\",\
             route_id=\"r\",route_template=\"{route}\",surface=\"app\""
        )
    };
    let prepare = labels("POST", "/v1/p/{digest}/votes");
    let context = labels("POST", "/v1/c/{height}");
    format!(
        "# HELP {SUM} seconds\n# TYPE {SUM} histogram\n\
         torii_http_request_duration_seconds_bucket{{{prepare},le=\"0.005\"}} 0\n\
         {SUM}{{{prepare}}} {seconds}\n{COUNT}{{{prepare}}} {prepares}\n\
         {SUM}{{{context}}} 0.5\n{COUNT}{{{context}}} 2\n\
         {OUTCOMES}{{{prepare},error_code=\"none\",status=\"200\"}} {prepares}\n\
         {OUTCOMES}{{{context},error_code=\"query_capacity_exceeded\",status=\"429\"}} {busy}\n\
         {OUTCOMES}_created{{x=\"y\"}} 1\nother_metric 7\n"
    )
}

#[test]
fn route_metrics_add_validators_and_subtract_an_earlier_read() -> Result<()> {
    let mut before = RouteMetrics::default();
    before.add(&exposition(1, 0.25, 1))?;
    let mut after = RouteMetrics::default();
    after.add(&exposition(3, 1.25, 1))?;
    after.add(&exposition(2, 1.0, 3))?;
    let run = after.since(&before)?;
    assert_eq!(
        run.report("x"),
        [
            "APS_ROUTE_TIME_V1 case=x requests=4 total_ms=2000.000 mean_ms=500.000 route=POST /v1/p/{digest}/votes",
            "APS_ROUTE_TIME_V1 case=x requests=2 total_ms=500.000 mean_ms=250.000 route=POST /v1/c/{height}",
            "APS_ROUTE_REFUSAL_V1 case=x requests=3 status=429 code=query_capacity_exceeded route=POST /v1/c/{height}",
        ]
    );
    // An unchanged counter is no request of this run, and a lower one is a restart.
    assert!(before.since(&before)?.report("x").is_empty());
    assert!(before.since(&after).is_err());
    assert!(RouteMetrics::default().since(&before).is_err());
    Ok(())
}

#[test]
fn route_metric_lines_keep_label_values_exact() {
    let (name, labels, value) = sample(r#"m{a="x y",b="q\"{z}\\,",c=""} 1.5"#).unwrap();
    assert_eq!((name, value), ("m", 1.5));
    assert_eq!(
        labels.into_iter().collect::<Vec<_>>(),
        [("a", "x y"), ("b", "q\"{z}\\,"), ("c", "")].map(|(k, v)| (k.to_owned(), v.to_owned()))
    );
    assert!(sample("plain 3").unwrap().1.is_empty());
    for invalid in [
        "",
        "m",
        "m x",
        r#"m{a="x} 1"#,
        r#"m{a="x"b="y"} 1"#,
        r#"m{a} 1"#,
        r#"m{a="x" 1"#,
    ] {
        assert!(sample(invalid).is_none(), "{invalid}");
    }
    let mut metrics = RouteMetrics::default();
    let unlabelled = format!("{COUNT} 1");
    let truncated = format!("{COUNT}{{method=\"POST\"");
    for invalid in [unlabelled, truncated] {
        assert!(metrics.add(&invalid).is_err());
    }
    assert_eq!(metrics, RouteMetrics::default());
}
