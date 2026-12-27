//! Command-line parsing and offline review of supplemental orders.

use super::{Command, RepairCommand, RepairPlanArgs, TestContext};
use clap::Parser as _;
use iroha::client::SorafsRecoveryPlan;
use iroha_data_model::{
    isi::{InstructionBox, sorafs::IssueReplicationOrder},
    sorafs::pin_registry::ReplicationOrderId,
};
use sorafs_manifest::capacity::{
    CapacityMetadataEntry, REPLICATION_ORDER_VERSION_V1, ReplicationAssignmentV1,
    ReplicationOrderSlaV1, ReplicationOrderV1,
};
use std::fs;

const TICKET: &str = "REP-LOST-1";
const MANIFEST: [u8; 32] = [0xab; 32];

#[derive(clap::Parser)]
struct Parser {
    #[command(subcommand)]
    command: Command,
}

fn plan() -> SorafsRecoveryPlan {
    let provider_id = [0xcd; 32];
    let order = ReplicationOrderV1 {
        version: REPLICATION_ORDER_VERSION_V1,
        order_id: ReplicationOrderV1::recovery_id(&MANIFEST, TICKET),
        manifest_cid: sorafs_manifest::canonical_manifest_root_cid([0x11; 32]),
        manifest_digest: MANIFEST,
        chunking_profile: "sorafs.sf1@1.0.0".into(),
        target_replicas: 1,
        assignments: vec![ReplicationAssignmentV1 {
            provider_id,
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
    };
    order.validate().expect("valid supplemental order");
    SorafsRecoveryPlan {
        instruction: IssueReplicationOrder::new(
            ReplicationOrderId::new(order.order_id),
            norito::encode_canonical(&order).expect("canonical order"),
            order.issued_at,
            order.deadline_at,
        ),
        provider_id,
    }
}

#[test]
fn repair_plan_requires_all_three_arguments_and_has_no_submit_option() {
    let digest = hex::encode(MANIFEST);
    let args = [
        "sorafs",
        "repair",
        "plan",
        "--ticket-id",
        TICKET,
        "--manifest-digest",
        &digest,
        "--out",
        "order.json",
    ];
    for start in [3, 5, 7] {
        let mut missing = args.to_vec();
        missing.drain(start..start + 2);
        assert!(Parser::try_parse_from(missing).is_err());
    }
    assert!(Parser::try_parse_from(args.into_iter().chain(["--submit"])).is_err());
}

#[test]
fn repair_plan_roundtrips_one_unsigned_stdin_instruction_and_preserves_existing_files() {
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("replacement.json");
    let digest = hex::encode(MANIFEST);
    let parsed = Parser::try_parse_from([
        "sorafs",
        "repair",
        "plan",
        "--ticket-id",
        TICKET,
        "--manifest-digest",
        &digest,
        "--out",
        output.to_str().unwrap(),
    ])
    .expect("repair plan command");
    let Command::Repair(RepairCommand::Plan(args)) = parsed.command else {
        panic!("expected repair plan");
    };
    let mut context = TestContext::new();
    let expected = plan();
    args.run_with(&mut context, |_, ticket, manifest| {
        assert_eq!(ticket.0, TICKET);
        assert_eq!(manifest, MANIFEST);
        Ok(expected.clone())
    })
    .expect("write unsigned order");
    let bytes = fs::read(&output).unwrap();
    let parsed: Vec<InstructionBox> = norito::json::from_slice(&bytes).expect("transaction stdin");
    let order = &expected.instruction;
    assert_eq!(parsed, vec![InstructionBox::from(order.clone())]);
    assert_eq!(context.printed.len(), 1);
    let summary: norito::json::Value = norito::json::from_str(&context.printed[0]).unwrap();
    assert_eq!(
        summary,
        norito::json!({
            "ticket_id": TICKET,
            "manifest_digest": digest,
            "order_id": (hex::encode(order.order_id.as_bytes())),
            "replacement_provider": (hex::encode(expected.provider_id)),
            "issued_epoch": (order.issued_epoch),
            "deadline_epoch": (order.deadline_epoch),
            "submitted": false
        })
    );

    fs::write(&output, b"previously reviewed").unwrap();
    assert!(args.run_with(&mut context, |_, _, _| Ok(expected)).is_err());
    assert_eq!(fs::read(&output).unwrap(), b"previously reviewed");
    assert_eq!(context.printed.len(), 1, "no success report on failure");
}

#[test]
fn invalid_bindings_and_refused_plans_leave_no_output() {
    let directory = tempfile::tempdir().unwrap();
    let out = directory.path().join("replacement.json");
    let mut context = TestContext::new();
    for (id, digest) in [
        ("rep-1", hex::encode(MANIFEST)),
        (TICKET, "AB".repeat(32)),
        (TICKET, "00".repeat(32)),
        (TICKET, "ab".repeat(31)),
    ] {
        let args = RepairPlanArgs {
            ticket_id: id.into(),
            manifest_digest: digest,
            out: out.clone(),
        };
        assert!(
            args.run_with(&mut context, |_, _, _| panic!("invalid local input"))
                .is_err()
        );
    }
    let args = RepairPlanArgs {
        ticket_id: TICKET.into(),
        manifest_digest: hex::encode(MANIFEST),
        out: out.clone(),
    };
    let err = args
        .run_with(&mut context, |_, _, _| eyre::bail!("planning denied"))
        .expect_err("refused request");
    assert!(err.to_string().contains("planning denied"));
    assert!(!out.exists());
    assert!(context.printed.is_empty());
}
