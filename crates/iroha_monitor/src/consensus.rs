//! Read-only Sumeragi observations. The node's round is independent of ledger sampling.
use crate::fetch::{PollingClient, STATUS_BODY_LIMIT, STATUS_HTTP_TIMEOUT, StatusPayload};
use iroha_data_model::{
    sumeragi::{PROTOCOL_VERSION, SumeragiStatus},
    sumeragi_lanes::SumeragiLaneStatus,
};
use iroha_model_base::topology::is_valid_committee_size;
use std::collections::BTreeSet;

#[derive(Clone, Debug, Default)]
pub(crate) struct Details {
    /// At least one route returned an HTTP response, including access denials.
    pub responded: bool,
    /// An operator was configured for these reads.
    pub signed: bool,
    pub global: Option<Round>,
    pub global_error: Option<String>,
    /// `Some([])` is a successful read with no committed lane records.
    pub lanes: Option<Vec<Lane>>,
    pub lanes_error: Option<String>,
}

impl Details {
    pub fn signed_read_failed(&self) -> bool {
        self.signed && (self.global_error.is_some() || self.lanes_error.is_some())
    }

    pub fn lanes(&self) -> &[Lane] {
        self.lanes.as_deref().unwrap_or_default()
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Lane {
    pub lane: u32,
    pub dataspace: u64,
    pub merged: u64,
    pub committed_height: Option<u64>,
    pub halted: bool,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Round {
    pub instance: String,
    pub height: u64,
    pub view: u64,
    pub committed_height: u64,
    pub applied_height: u64,
    pub stage: u8,
    pub high_qc_view: Option<u64>,
    pub leader: Option<String>,
    pub signer: Option<String>,
    pub halted: Option<String>,
    pub awaiting: bool,
    pub abstaining: bool,
    pub unanchored: bool,
}

impl From<SumeragiStatus> for Round {
    fn from(s: SumeragiStatus) -> Self {
        use std::fmt::Write as _;
        let mut instance = format!("{}:", s.config_fingerprint);
        for byte in s.instance {
            write!(&mut instance, "{byte:02x}").expect("write to String");
        }
        Self {
            instance,
            height: s.height,
            view: s.view,
            stage: s.stage,
            committed_height: s.committed_height,
            applied_height: s.applied_height,
            high_qc_view: s.high_qc_view,
            leader: s.leader.map(|k| k.to_string()),
            signer: s.signer.map(|k| k.to_string()),
            halted: s.halted.map(|reason| format!("{reason:?}")),
            awaiting: s.awaiting,
            abstaining: s.abstaining,
            unanchored: s.unanchored,
        }
    }
}

impl From<SumeragiLaneStatus> for Lane {
    fn from(s: SumeragiLaneStatus) -> Self {
        Self {
            lane: s.record.lane.as_u32(),
            dataspace: s.record.dataspace.as_u64(),
            merged: s.record.merged.height,
            committed_height: s.instance.as_ref().map(|round| round.committed_height),
            halted: s.instance.as_ref().is_some_and(SumeragiStatus::is_halted),
        }
    }
}

async fn observe<T: norito::json::JsonDeserialize>(
    client: &PollingClient,
    endpoint: &str,
    route: &str,
    operator: Option<&crate::operator::Operator>,
    responded: &mut bool,
) -> Result<T, String> {
    let url = format!("{endpoint}/v1/sumeragi/{route}");
    let (client, headers) = match operator {
        None => (client, reqwest::header::HeaderMap::new()),
        Some(signer) => {
            let url = reqwest::Url::parse(&url).map_err(|_| "invalid operator URL")?;
            let headers = signer
                .headers(&url)
                .map_err(|_| "operator signing failed")?;
            (&signer.client, headers)
        }
    };
    let response = client
        .get_json(&url, STATUS_BODY_LIMIT, STATUS_HTTP_TIMEOUT, headers)
        .await;
    *responded = response
        .as_ref()
        .map_or_else(|e| e.http_status().is_some(), |_| true);
    let response = response.map_err(|err| match err.http_status() {
        Some(code @ (reqwest::StatusCode::FORBIDDEN | reqwest::StatusCode::UNAUTHORIZED))
            if operator.is_none() =>
        {
            format!("{code} · supply --network-id and --operator-private-key-file")
        }
        Some(code) => code.to_string(),
        None => err.to_string(),
    })?;
    if response.truncated {
        return Err(format!("body exceeds {STATUS_BODY_LIMIT} bytes"));
    }
    // Diagnostics also appear in single-line output. Keep response text out of it.
    norito::json::from_slice(&response.body).map_err(|_| format!("invalid {route} response"))
}

pub(crate) async fn poll(
    client: &PollingClient,
    endpoint: &str,
    operator: Option<&crate::operator::Operator>,
) -> Details {
    let (mut global_http, mut lanes_http) = (false, false);
    let (global, lanes) = tokio::join!(
        observe::<SumeragiStatus>(client, endpoint, "status", operator, &mut global_http),
        observe::<Vec<SumeragiLaneStatus>>(client, endpoint, "lanes", operator, &mut lanes_http),
    );
    let global = global.and_then(|s| {
        validate_version(&s)?;
        Ok(s)
    });
    let lanes = lanes.and_then(|rows| {
        for status in rows.iter().filter_map(|lane| lane.instance.as_ref()) {
            validate_version(status)?;
        }
        Ok(rows)
    });
    Details {
        responded: global_http || lanes_http,
        signed: operator.is_some(),
        global_error: global.as_ref().err().cloned(),
        global: global.ok().map(Round::from),
        lanes_error: lanes.as_ref().err().cloned(),
        lanes: lanes
            .ok()
            .map(|rows| rows.into_iter().map(Lane::from).collect()),
    }
}

fn validate_version(status: &SumeragiStatus) -> Result<(), String> {
    if status.protocol_version != PROTOCOL_VERSION {
        Err(format!(
            "unsupported Sumeragi version {}",
            status.protocol_version
        ))
    } else {
        Ok(())
    }
}

pub(crate) fn demo(index: usize, count: usize, status: &StatusPayload) -> Details {
    let blocks = status.blocks;
    let leader = blocks % count.max(1) as u64 + 1;
    Details {
        global: Some(Round {
            instance: "demo".into(),
            height: blocks.saturating_add(1),
            leader: Some(format!("peer-{leader}")),
            signer: Some(format!("peer-{index}")),
            committed_height: blocks,
            applied_height: blocks,
            ..Round::default()
        }),
        lanes: Some(vec![Lane {
            lane: 1,
            dataspace: 1,
            merged: blocks / 2,
            committed_height: Some(blocks / 2),
            halted: false,
        }]),
        ..Details::default()
    }
}

pub(crate) fn committee_size(raw: &str) -> Result<usize, String> {
    raw.parse::<usize>()
        .ok()
        .filter(|&n| is_valid_committee_size(n))
        .ok_or_else(|| "expected a committee of 4, 7, 10, …, 31 validators".into())
}

/// Compare only unique, eligible signers reporting the same instance and round.
/// The tool never infers a committee from transport peers or from the attach list.
pub(crate) fn quorum<'a>(
    reference: &Round,
    rounds: impl Iterator<Item = &'a Round>,
    size: Option<usize>,
) -> String {
    let signers = rounds
        .filter(|round| {
            round.instance == reference.instance
                && round.height == reference.height
                && round.view == reference.view
                && round.leader == reference.leader
                && !round.abstaining
                && !round.awaiting
                && !round.unanchored
                && round.halted.is_none()
        })
        .filter_map(|round| round.signer.as_deref())
        .collect::<BTreeSet<_>>()
        .len();
    match size {
        Some(n) if signers > n => format!("{signers} signers exceed expected {n}"),
        Some(n) => {
            let q = n - (n - 1) / 3;
            format!("{signers} signers observed / {q} needed")
        }
        None => format!("{signers} signers observed / threshold unknown"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn counts_distinct_eligible_signers_in_the_same_round() {
        assert_eq!(committee_size("4"), Ok(4));
        assert!(committee_size("5").is_err());
        assert!(committee_size("34").is_err());
        let status = StatusPayload::default();
        let first = demo(1, 4, &status).global.unwrap();
        let second = demo(2, 4, &status).global.unwrap();
        let mut other = demo(3, 4, &status).global.unwrap();
        other.view += 1;
        let mut halted = demo(4, 4, &status).global.unwrap();
        halted.halted = Some("DriverAnomaly".into());
        let peers = [&first, &first, &second, &other, &halted];
        assert_eq!(
            quorum(&first, peers.into_iter(), Some(4)),
            "2 signers observed / 3 needed"
        );
        assert!(quorum(&first, peers.into_iter(), None).contains("threshold unknown"));
    }

    #[tokio::test]
    async fn independent_status_and_lane_reads() {
        let client = PollingClient::new().unwrap();
        let stub = axum::Router::new()
            .route("/v1/sumeragi/status", axum::routing::get(|| async { "{}" }))
            .route("/v1/sumeragi/lanes", axum::routing::get(|| async { "[]" }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, stub).await.unwrap() });
        let details = poll(&client, &endpoint, None).await;
        assert!(
            details
                .global_error
                .as_deref()
                .unwrap()
                .contains("invalid status")
        );
        assert_eq!(details.lanes_error, None);
        assert!(matches!(details.lanes.as_deref(), Some([])));
        task.abort();
    }

    fn fixture(rows: &'static str, name: &str) -> &'static str {
        rows.lines()
            .find_map(|line| {
                let mut cols = line.split('\t');
                (cols.next()? == name).then(|| cols.next().unwrap())
            })
            .unwrap()
    }

    #[tokio::test]
    async fn native_round_and_lane_fixtures_reject_other_protocols() {
        let status = fixture(
            include_str!("../../../fixtures/sumeragi/native_status_v1.tsv"),
            "validator",
        );
        let lanes = fixture(
            include_str!("../../../fixtures/sumeragi/native_lanes_v1.tsv"),
            "running_lane",
        );
        let stub = axum::Router::new()
            .route(
                "/v1/sumeragi/status",
                axum::routing::get(move || async move { status }),
            )
            .route(
                "/v1/sumeragi/lanes",
                axum::routing::get(move || async move { lanes }),
            )
            .route(
                "/wrong/v1/sumeragi/status",
                axum::routing::get(move || async move {
                    status.replace(r#""protocol_version":1"#, r#""protocol_version":2"#)
                }),
            )
            .route(
                "/wrong/v1/sumeragi/lanes",
                axum::routing::get(move || async move {
                    lanes.replace(r#""protocol_version":1"#, r#""protocol_version":2"#)
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, stub).await.unwrap() });
        let client = PollingClient::new().unwrap();
        let details = poll(&client, &endpoint, None).await;
        assert_eq!(details.global_error, None);
        assert_eq!(details.lanes_error, None);
        let round = details.global.as_ref().unwrap();
        assert_eq!(round.view, u64::MAX);
        assert_eq!((round.committed_height, round.applied_height), (14, 13));
        assert!(round.signer.is_some());
        assert_eq!(details.lanes()[0].lane, 1);
        let mismatch = poll(&client, &format!("{endpoint}/wrong"), None).await;
        for error in [mismatch.global_error, mismatch.lanes_error] {
            assert_eq!(error.as_deref(), Some("unsupported Sumeragi version 2"));
        }
        task.abort();
    }
}
