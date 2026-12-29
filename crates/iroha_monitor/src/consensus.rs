//! Read-only Sumeragi observations. The node's round is independent of ledger sampling.
use crate::fetch::{PollingClient, STATUS_BODY_LIMIT, STATUS_HTTP_TIMEOUT, StatusPayload};
use iroha_data_model::{
    sumeragi::{PROTOCOL_VERSION, SumeragiStatus},
    sumeragi_lanes::SumeragiLaneStatus,
};
use iroha_model_base::topology::is_valid_committee_size;
use std::{collections::BTreeSet, fmt::Write as _};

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

    pub fn lane_issue(&self) -> Option<(&Lane, &'static str)> {
        self.lanes()
            .iter()
            .find_map(|lane| lane.issue(self.global.as_ref()).map(|issue| (lane, issue)))
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Lane {
    pub lane: u32,
    pub dataspace: u64,
    pub incarnation: [u8; 32],
    pub committee_size: usize,
    pub active_from: u64,
    pub closing: Option<u64>,
    pub merged: u64,
    pub merged_at: u64,
    pub rescued: u64,
    pub instance: Option<Round>,
    /// Local observation while the lane driver starts after activation.
    pub starting: bool,
}

impl Lane {
    pub fn incarnation_prefix(&self) -> String {
        let mut prefix = String::with_capacity(12 + '…'.len_utf8());
        for byte in &self.incarnation[..6] {
            write!(&mut prefix, "{byte:02x}").expect("write to String");
        }
        prefix.push('…');
        prefix
    }

    /// The runner starts a member or observer at the global *applied* height.
    /// A peer may return a lane record before it can run that instance.
    pub fn issue(&self, global: Option<&Round>) -> Option<&'static str> {
        match &self.instance {
            Some(round) if round.halted.is_some() => Some("HALTED"),
            Some(round) if round.unanchored => Some("Unanchored key"),
            Some(round) if round.awaiting => Some("Awaiting configuration"),
            None if !self.starting
                && global.is_some_and(|r| r.applied_height >= self.active_from) =>
            {
                Some("No local instance")
            }
            _ => None,
        }
    }

    pub fn state(&self, global: Option<&Round>) -> &'static str {
        if let Some(issue) = self.issue(global) {
            return issue;
        }
        match (&self.instance, global) {
            (Some(_), _) if self.closing.is_some() => "Closing",
            (Some(_), _) => "Running",
            (None, Some(_)) if self.starting => "Waiting for instance",
            (None, Some(_)) => "Pending activation",
            (None, None) => "Activation unknown",
        }
    }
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
            incarnation: s.record.incarnation,
            committee_size: s.record.committee.len(),
            active_from: s.record.active_from,
            closing: s.record.closing,
            merged: s.record.merged.height,
            merged_at: s.record.merged_at,
            rescued: s.record.rescued,
            instance: s.instance.map(Round::from),
            starting: false,
        }
    }
}

// Torii serves every committed record and local round in a single list. The
// running-lane fixture grows from ~3 KiB at four members to ~10 KiB at 31.
// Allow 16 KiB per possible record in aggregate, including wider counters.
const LANES_BODY_LIMIT: usize = 16 * 1024 * iroha_data_model::nexus::MAX_ACTIVE_EXECUTION_LANES;

async fn observe<T: norito::json::JsonDeserialize>(
    client: &PollingClient,
    endpoint: &str,
    route: &str,
    body_limit: usize,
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
        .get_json(&url, body_limit, STATUS_HTTP_TIMEOUT, headers)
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
        return Err(format!("body exceeds {body_limit} bytes"));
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
        observe::<SumeragiStatus>(
            client,
            endpoint,
            "status",
            STATUS_BODY_LIMIT,
            operator,
            &mut global_http
        ),
        observe::<Vec<SumeragiLaneStatus>>(
            client,
            endpoint,
            "lanes",
            LANES_BODY_LIMIT,
            operator,
            &mut lanes_http
        ),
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
            merged_at: blocks / 2 * 2,
            committee_size: count,
            instance: Some(Round {
                instance: "demo-lane".into(),
                height: blocks / 2 + 1,
                committed_height: blocks / 2,
                applied_height: blocks / 2,
                signer: Some(format!("peer-{index}")),
                ..Round::default()
            }),
            ..Lane::default()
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
    fn incarnation_prefix_keeps_six_zero_padded_bytes_in_order() {
        let mut lane = Lane::default();
        lane.incarnation[..7].copy_from_slice(&[0, 1, 15, 16, 171, 255, 42]);
        assert_eq!(lane.incarnation_prefix(), "00010f10abff…");
    }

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
    async fn full_lane_list_has_its_own_bounded_response_budget() {
        use axum::{Router, body::Bytes, routing::get};
        use iroha_model_base::topology::LaneId;

        let status = fixture(
            include_str!("../../../fixtures/sumeragi/native_status_v1.tsv"),
            "validator",
        );
        let fixture_rows = fixture(
            include_str!("../../../fixtures/sumeragi/native_lanes_v1.tsv"),
            "running_lane",
        );
        let template = norito::json::from_json::<Vec<SumeragiLaneStatus>>(fixture_rows)
            .unwrap()
            .pop()
            .unwrap();
        let rows: Vec<_> = (1..=64_u32)
            .map(|id| {
                let mut row = template.clone();
                row.record.lane = LaneId::new(id);
                row.record.incarnation[..4].copy_from_slice(&id.to_be_bytes());
                row.instance.as_mut().unwrap().instance[..4].copy_from_slice(&id.to_be_bytes());
                row
            })
            .collect();
        let mut body = norito::json::to_json(&rows).unwrap().into_bytes();
        assert!(body.len() > STATUS_BODY_LIMIT && body.len() < LANES_BODY_LIMIT);
        // JSON whitespace changes the wire length without changing the list.
        body.resize(LANES_BODY_LIMIT + 1, b' ');
        let over = Bytes::from(body);
        let exact = over.slice(..LANES_BODY_LIMIT);
        let mut large_status = status.as_bytes().to_vec();
        large_status.resize(STATUS_BODY_LIMIT + 1, b' ');
        let stub = Router::new()
            .route(
                "/v1/sumeragi/status",
                get(move || async move { large_status }),
            )
            .route("/v1/sumeragi/lanes", get(move || async move { exact }))
            .route(
                "/over/v1/sumeragi/status",
                get(move || async move { status }),
            )
            .route("/over/v1/sumeragi/lanes", get(move || async move { over }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, stub).await.unwrap() });
        let client = PollingClient::new().unwrap();
        let valid = poll(&client, &endpoint, None).await;
        assert_eq!(valid.lanes_error, None);
        assert_eq!(valid.lanes().len(), rows.len());
        assert_eq!(valid.lanes().last().unwrap().lane, 64);
        assert_eq!(
            valid.global_error,
            Some(format!("body exceeds {STATUS_BODY_LIMIT} bytes"))
        );
        let oversized = poll(&client, &format!("{endpoint}/over"), None).await;
        assert!(oversized.global.is_some());
        assert!(oversized.lanes.is_none());
        assert_eq!(
            oversized.lanes_error,
            Some(format!("body exceeds {LANES_BODY_LIMIT} bytes"))
        );
        task.abort();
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
        let lane = &details.lanes()[0];
        assert_eq!((lane.dataspace, lane.lane, lane.committee_size), (0, 1, 4));
        assert_eq!((lane.active_from, lane.merged, lane.merged_at), (42, 7, 57));
        assert_eq!(lane.incarnation_prefix(), "111111111111…");
        let instance = lane.instance.as_ref().unwrap();
        assert_eq!(
            (instance.height, instance.view, instance.applied_height),
            (8, 1, 7)
        );
        assert_eq!(lane.state(Some(round)), "Running");
        let mismatch = poll(&client, &format!("{endpoint}/wrong"), None).await;
        for error in [mismatch.global_error, mismatch.lanes_error] {
            assert_eq!(error.as_deref(), Some("unsupported Sumeragi version 2"));
        }
        task.abort();
    }
}
