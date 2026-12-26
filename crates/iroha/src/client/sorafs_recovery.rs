//! Authenticated, read-only SoraFS replacement planning.
use super::{APPLICATION_NORITO, Client, Response, SorafsEndpoint, StatusCode};
use eyre::{Result, ensure, eyre};
use iroha_data_model::isi::sorafs::IssueReplicationOrder;
use sorafs_manifest::{capacity::ReplicationOrderV1, repair::RepairTicketId};

const MAX_ORDER_BYTES: usize = 64 * 1024;

/// An unsigned proposal for review. Issuance rechecks the selected ledger rules.
#[derive(Debug, Clone)]
pub struct SorafsRecoveryPlan {
    /// Native instruction whose exact bytes may be submitted after review.
    pub instruction: IssueReplicationOrder,
    /// The single spare committed by the order.
    pub provider_id: [u8; 32],
}

impl Client {
    /// Ask Torii for one supplemental order matching a terminal ticket and the
    /// caller's expected manifest. This signs the read request only.
    ///
    /// # Errors
    /// Returns an error for an invalid ticket, denied planning request,
    /// transport failure or an unbound or malformed replacement.
    pub fn plan_sorafs_recovery(
        &self,
        ticket: &RepairTicketId,
        manifest: [u8; 32],
    ) -> Result<SorafsRecoveryPlan> {
        ticket
            .validate()
            .map_err(|_| eyre!("invalid repair ticket"))?;
        ensure!(manifest != [0; 32], "expected manifest must not be zero");
        let endpoint = SorafsEndpoint::account_json_post("v1/sorafs/repair/plan")
            .with_content_type(APPLICATION_NORITO)
            .with_accept(APPLICATION_NORITO)
            .with_max_response_bytes(MAX_ORDER_BYTES);
        let response =
            self.send_sorafs_endpoint(endpoint, norito::encode_canonical(ticket)?, |_| {})?;
        checked_plan(response, ticket, manifest)
    }
}

fn checked_plan(
    response: Response<Vec<u8>>,
    ticket: &RepairTicketId,
    manifest: [u8; 32],
) -> Result<SorafsRecoveryPlan> {
    ensure!(
        response.status() == StatusCode::OK,
        "recovery planning refused with HTTP {}",
        response.status()
    );
    let mut types = response.headers().get_all("content-type").iter();
    ensure!(
        types.next().and_then(|v| v.to_str().ok()) == Some(APPLICATION_NORITO)
            && types.next().is_none()
            && response.body().len() <= MAX_ORDER_BYTES,
        "expected one bounded Norito recovery plan"
    );
    let limits = || norito::DecodeLimits::new(4096, MAX_ORDER_BYTES, 4096, MAX_ORDER_BYTES * 4, 16);
    let instruction: IssueReplicationOrder =
        norito::decode_canonical_with_limits(response.body(), limits())
            .map_err(|_| eyre!("invalid recovery instruction"))?;
    let payload: ReplicationOrderV1 =
        norito::decode_canonical_with_limits(&instruction.order_payload, limits())
            .map_err(|_| eyre!("invalid recovery order"))?;
    payload
        .validate()
        .map_err(|_| eyre!("invalid supplemental order"))?;
    ensure!(
        instruction.musubi_archive.is_none()
            && payload.manifest_digest == manifest
            && payload.recovery_ticket() == Some(ticket.0.as_str())
            && *instruction.order_id.as_bytes() == payload.order_id
            && instruction.issued_epoch == payload.issued_at
            && instruction.deadline_epoch == payload.deadline_at
            && payload.deadline_at.checked_sub(payload.issued_at)
                == Some(u64::from(payload.sla.ingest_deadline_secs))
            && payload.assignments[0].provider_id != [0; 32],
        "recovery instruction differs from the requested ticket, manifest or assignment"
    );
    Ok(SorafsRecoveryPlan {
        instruction,
        provider_id: payload.assignments[0].provider_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        client::evidence_http_tests::{
            base_url, capture_request, capture_requests, client_with_base_url,
        },
        http::Method,
    };
    use iroha_data_model::{musubi::ArchiveId, sorafs::pin_registry::ReplicationOrderId};
    use sorafs_manifest::capacity::{
        CapacityMetadataEntry, REPLICATION_ORDER_VERSION_V1, ReplicationAssignmentV1,
        ReplicationOrderSlaV1,
    };

    const TICKET: &str = "REP-LOST-1";
    const MANIFEST: [u8; 32] = [0xab; 32];
    const SPARE: [u8; 32] = [0xcd; 32];

    fn order() -> ReplicationOrderV1 {
        ReplicationOrderV1 {
            version: REPLICATION_ORDER_VERSION_V1,
            order_id: ReplicationOrderV1::recovery_id(&MANIFEST, TICKET),
            manifest_cid: sorafs_manifest::canonical_manifest_root_cid([0x11; 32]),
            manifest_digest: MANIFEST,
            chunking_profile: "sorafs.sf1@1.0.0".into(),
            target_replicas: 1,
            assignments: vec![ReplicationAssignmentV1 {
                provider_id: SPARE,
                slice_gib: 1,
                lane: None,
            }],
            issued_at: 1_700_000_000,
            deadline_at: 1_700_000_300,
            sla: ReplicationOrderSlaV1 {
                ingest_deadline_secs: 300,
                min_availability_percent_milli: 99_000,
                min_por_success_percent_milli: 98_000,
            },
            metadata: vec![CapacityMetadataEntry {
                key: "sorafs.repair_ticket".into(),
                value: TICKET.into(),
            }],
        }
    }

    fn instruction(order: &ReplicationOrderV1) -> IssueReplicationOrder {
        IssueReplicationOrder::new(
            ReplicationOrderId::new(order.order_id),
            norito::encode_canonical(order).expect("encode order"),
            order.issued_at,
            order.deadline_at,
        )
    }

    fn response(instruction: &IssueReplicationOrder) -> Response<Vec<u8>> {
        Response::builder()
            .header("Content-Type", APPLICATION_NORITO)
            .body(norito::encode_canonical(instruction).expect("encode instruction"))
            .expect("response")
    }

    fn check(response: Response<Vec<u8>>) -> Result<SorafsRecoveryPlan> {
        checked_plan(response, &RepairTicketId(TICKET.into()), MANIFEST)
    }

    #[test]
    fn planning_signs_only_the_canonical_ticket_and_returns_the_exact_order() {
        let ticket = RepairTicketId(TICKET.into());
        let expected = instruction(&order());
        let client = client_with_base_url(base_url());
        let (result, request) = capture_request(response(&expected), |transport| {
            client
                .clone()
                .with_test_http_transport(transport)
                .plan_sorafs_recovery(&ticket, MANIFEST)
        });
        let plan = result.expect("valid recovery plan");
        assert_eq!(plan.provider_id, SPARE);
        assert_eq!(plan.instruction, expected);
        assert_eq!(request.method, Method::POST);
        assert_eq!(request.url.path(), "/v1/sorafs/repair/plan");
        assert_eq!(request.url.query(), None);
        assert_eq!(request.body, norito::encode_canonical(&ticket).unwrap());
        assert_eq!(request.max_response_bytes, MAX_ORDER_BYTES);
        crate::client::tests::assert_canonical_account_signed_request(&client, &request);
        for name in ["Content-Type", "Accept"] {
            let media: Vec<_> = request
                .headers
                .iter()
                .filter(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.as_str())
                .collect();
            assert_eq!(media, [APPLICATION_NORITO]);
        }
    }

    #[test]
    fn invalid_binding_never_reaches_the_transport() {
        let ((), requests) = capture_requests(response(&instruction(&order())), |transport| {
            let client = client_with_base_url(base_url()).with_test_http_transport(transport);
            for (id, digest) in [("rep-lost-1", MANIFEST), (TICKET, [0; 32])] {
                assert!(
                    client
                        .plan_sorafs_recovery(&RepairTicketId(id.into()), digest)
                        .is_err()
                );
            }
        });
        assert!(requests.is_empty());
    }

    #[test]
    fn rejects_other_valid_tickets_and_manifests_even_with_recomputed_ids() {
        for (id, digest) in [("REP-LOST-2", MANIFEST), (TICKET, [0xac; 32])] {
            let mut other = order();
            other.manifest_digest = digest;
            other.metadata[0].value = id.into();
            other.order_id = ReplicationOrderV1::recovery_id(&digest, id);
            assert_eq!(other.recovery_ticket(), Some(id));
            other.validate().expect("valid order for another request");
            assert!(check(response(&instruction(&other))).is_err());
        }
        let mut unrelated_id = order();
        unrelated_id.order_id = [0x33; 32];
        unrelated_id.validate().expect("valid ordinary order");
        assert!(check(response(&instruction(&unrelated_id))).is_err());
    }

    #[test]
    fn rejects_substituted_instruction_fields_and_non_recovery_assignments() {
        let original = instruction(&order());
        let mut altered = original.clone();
        altered.order_id = ReplicationOrderId::new([0x77; 32]);
        assert!(check(response(&altered)).is_err());
        altered = original.clone();
        altered.issued_epoch += 1;
        assert!(check(response(&altered)).is_err());
        altered = original.clone();
        altered.deadline_epoch += 1;
        assert!(check(response(&altered)).is_err());
        assert!(
            check(response(
                &original.for_musubi_archive(ArchiveId::new([1; 32]))
            ))
            .is_err()
        );

        let mut changed = order();
        changed.deadline_at += 1;
        changed.validate().expect("valid wider SLA window");
        assert!(check(response(&instruction(&changed))).is_err());
        let mut changed = order();
        changed.assignments[0].lane = Some("global".into());
        assert!(check(response(&instruction(&changed))).is_err());
        let mut changed = order();
        changed.assignments.push(ReplicationAssignmentV1 {
            provider_id: [0xde; 32],
            slice_gib: 1,
            lane: None,
        });
        changed.validate().expect("valid ordinary assignment list");
        assert!(check(response(&instruction(&changed))).is_err());
        let mut changed = order();
        changed.assignments[0].provider_id = [0; 32];
        assert!(check(response(&instruction(&changed))).is_err());
        let mut changed = order();
        changed.assignments.clear();
        assert!(check(response(&instruction(&changed))).is_err());
    }

    #[test]
    fn rejects_refusals_ambiguous_media_types_and_noncanonical_frames() {
        let mut original = instruction(&order());
        let mut refused = response(&original);
        *refused.status_mut() = StatusCode::FORBIDDEN;
        assert!(check(refused).is_err());
        for types in [
            vec![],
            vec!["application/json"],
            vec![APPLICATION_NORITO; 2],
        ] {
            let mut reply = response(&original);
            reply.headers_mut().clear();
            for media in types {
                reply
                    .headers_mut()
                    .append("content-type", media.parse().unwrap());
            }
            assert!(check(reply).is_err());
        }
        let mut oversized = response(&original);
        oversized.body_mut().resize(MAX_ORDER_BYTES + 1, 0);
        assert!(
            check(oversized)
                .unwrap_err()
                .to_string()
                .contains("bounded")
        );
        let mut extra = response(&original);
        extra.body_mut().push(0);
        assert!(check(extra).is_err());
        original.order_payload.push(0);
        assert!(check(response(&original)).is_err());
    }
}
