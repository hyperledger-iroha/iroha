//! Rolling publication tests exercise distinct validator keys and the helper EOF barrier.
use super::*;
use clap::Parser as _;

#[derive(clap::Parser)]
struct ServiceParser {
    #[command(subcommand)]
    command: ServiceCommand,
}

#[test]
fn rolling_preseed_preserves_replica_and_pin_minima() {
    let targets = test_inrou_placement_targets(4)
        .into_iter()
        .collect::<Vec<_>>();
    let config = |count, targets| {
        PreseedPreparation::new(
            count,
            targets,
            &[],
            test_inrou_preseed_capacity(),
            None,
            None,
        )
    };
    assert!(config(3, targets[..2].to_vec()).is_err());
    assert!(config(4, targets[..3].to_vec()).is_err());
    let mut duplicate = targets.clone();
    duplicate[0].peer_id = duplicate[1].peer_id.clone();
    assert!(config(4, duplicate).is_err());
    let mut duplicate = targets.clone();
    duplicate[0].validator_account_id = duplicate[1].validator_account_id.clone();
    assert!(config(4, duplicate).is_err());
    assert_eq!(config(4, targets).unwrap().placement_targets().len(), 4);
    assert!(
        ServiceParser::try_parse_from([
            "service",
            "deploy",
            "--bundle-file",
            "bundle.tgz",
            "--sorafs-retention-epoch",
            "1",
            "--inrou-preseed-receipt",
            "batch.json",
            "--inrou-host-receipt",
            "host.json",
        ])
        .is_err()
    );
}

#[test]
fn rolling_preseed_requires_matching_signatures_and_exact_release_before_deploy() {
    let (dir, _) = service_fixture("rolling_preseed", InitTemplate::HttpService);
    let dir = dir.canonicalize().unwrap();
    let bundle_file = prepare_http_service_bundle(&dir, "deploy");
    let publisher = soracloud_fixture_key_pair(0x20);
    let authority = AccountId::new(publisher.public_key().clone());
    install_mock_submission_config(&authority, &publisher);
    let network = soracloud_submission_config()
        .unwrap()
        .network_id
        .to_string();
    let targets = test_inrou_preseed_targets(&dir);
    let capacity = test_inrou_preseed_capacity().unwrap();
    let export = |name: &str, retention| {
        let output = dir.join(name);
        let mut args = vec![
            "service".to_owned(),
            "preseed".to_owned(),
            "--container".into(),
            dir.join("container_manifest.json").display().to_string(),
            "--service".into(),
            dir.join("service_manifest.json").display().to_string(),
            "--bundle-file".into(),
            bundle_file.display().to_string(),
            "--sorafs-retention-epoch".into(),
            format!("{retention}"),
            "--inrou-preseed-max-capacity-bytes".into(),
            capacity.to_string(),
            "--receipt-out".into(),
            output.display().to_string(),
        ];
        for target in targets.iter().rev() {
            args.push("--inrou-preseed-placement".into());
            args.push(format!(
                "{},{}",
                target.validator_account_id, target.peer_id
            ));
        }
        let ServiceCommand::Preseed(args) = ServiceParser::try_parse_from(args).unwrap().command
        else {
            unreachable!()
        };
        let staged = args.run(&publisher).unwrap();
        assert!(staged.receipt.is_none());
        assert_eq!(staged.status, "awaiting_host_receipts");
        PathBuf::from(staged.receipt_path)
    };
    let plan = export("release", test_sorafs_retention_epoch().get());
    let alternate = export("alternate", test_sorafs_retention_epoch().get() + 1);
    let (helper, digest) = test_inrou_preseed_helper(&dir);
    let ingest = |plan: &Path, index: usize, seed, network: &str, name: &str| -> Result<PathBuf> {
        let host = &targets[index];
        let path = test_inrou_preseed_receipt_output(&dir, name);
        let binding = format!(
            "{},{},{}",
            host.validator_account_id,
            host.peer_id,
            host.data_dir.display()
        );
        let ServiceCommand::PreseedHost(args) = ServiceParser::try_parse_from([
            "service",
            "preseed-host",
            "--publisher",
            &publisher.public_key().to_string(),
            "--plan",
            plan.to_str().unwrap(),
            "--inrou-preseed-target",
            &binding,
            "--inrou-preseed-max-capacity-bytes",
            &capacity.to_string(),
            "--inrou-preseed-helper",
            helper.as_ref().unwrap().to_str().unwrap(),
            "--inrou-preseed-helper-sha256",
            digest.as_deref().unwrap(),
            "--receipt-out",
            path.to_str().unwrap(),
        ])?
        .command
        else {
            unreachable!()
        };
        args.run(&soracloud_fixture_key_pair(seed), network)?;
        assert!(!fs::read_to_string(&path)?.contains(host.data_dir.to_str().unwrap()));
        Ok(path)
    };
    assert!(ingest(&plan, 0, 0x71, &network, "wrong-host").is_err());
    assert!(ingest(&plan, 0, 0x70, "other-network", "wrong-network").is_err());
    let paths = vec![
        ingest(&plan, 2, 0x72, &network, "host2").unwrap(),
        ingest(&plan, 0, 0x70, &network, "host0").unwrap(),
        ingest(&plan, 1, 0x71, &network, "host1").unwrap(),
    ];
    let merge = |paths: &[PathBuf]| {
        load_publication_qualification(Some(3), None, paths, publisher.public_key())
    };
    assert!(merge(&paths[..2]).is_err());
    let mut bad = paths.clone();
    bad[0] = paths[1].clone();
    assert!(merge(&bad).is_err());
    bad[0] = ingest(&alternate, 2, 0x72, &network, "changed").unwrap();
    assert!(merge(&bad).is_err());
    let alternate_payload = alternate.parent().unwrap().join("0.bin");
    fs::write(alternate_payload, b"altered").unwrap();
    assert!(ingest(&alternate, 2, 0x72, &network, "corrupt").is_err());
    assert!(
        load_publication_qualification(
            Some(3),
            None,
            &paths,
            soracloud_fixture_key_pair(0x99).public_key()
        )
        .is_err()
    );
    let qualification = merge(&paths).unwrap().unwrap();
    qualification.revalidate().unwrap();
    let mismatch = qualification.require_exact_artifacts(&[]).unwrap_err();
    assert!(mismatch.to_string().contains("exact prepared artifacts"));
    // Change only the signed digest in otherwise canonical JSON.
    let original = fs::read_to_string(&paths[0]).unwrap();
    let receipt: Value = json::from_str(&original).unwrap();
    let digest = receipt
        .get("ingest")
        .unwrap()
        .get("session_digest")
        .unwrap();
    let changed = original.replacen(
        &json::to_string(digest).unwrap(),
        &json::to_string(&Hash::new(b"another local session")).unwrap(),
        1,
    );
    assert_ne!(original, changed);
    fs::write(&paths[0], changed).unwrap();
    assert!(merge(&paths).is_err());
    assert!(qualification.revalidate().is_err());
    fs::write(&paths[0], original).unwrap();
    // Online publication can only read receipts. No validator store or plan is available.
    for target in &targets {
        fs::remove_dir(&target.data_dir).unwrap();
    }
    fs::remove_dir_all(plan.parent().unwrap()).unwrap();
    let server = mock_bundle_mutation_server(
        &dir,
        "/v1/soracloud/deploy",
        &mock_soracloud_draft_response(&authority, &publisher),
        &mock_control_plane_status_payload(&[]),
        "encode pin response",
        "encode deploy response",
    );
    let release = wait_tests::receipt_path(&dir);
    let result = DeployArgs {
        container: dir.join("container_manifest.json"),
        service: dir.join("service_manifest.json"),
        bundle_file,
        sorafs_retention_epoch: test_sorafs_retention_epoch(),
        initial_configs: None,
        initial_secrets: None,
        inrou_preseed_receipt: None,
        receipt_out: Some(release.clone()),
        inrou_host_receipts: paths,
        torii_url: Some(server.base_url.clone()),
        api_token: Some("token".to_owned()),
        timeout_secs: 5,
    }
    .run(MutationMode::Deploy, &authority, &publisher)
    .unwrap();
    assert_eq!(result.service_name, "echo_console");
    assert_eq!(
        result
            .response
            .get("deployment_status")
            .and_then(Value::as_str),
        Some("revision_unconfirmed")
    );
    assert!(
        result
            .response
            .pointer("/submission/submitted_tx_hash")
            .is_some()
    );
    assert!(result.response.get("inrou_readiness").is_none());
    let observed = wait_tests::observe_release(&server, &release, false);
    assert_eq!(
        observed.pointer("/release/submission/submitted_tx_hash"),
        result.response.pointer("/submission/submitted_tx_hash"),
    );
    assert_eq!(
        observed
            .pointer("/services/0/revision_confirmed")
            .and_then(Value::as_bool),
        Some(false),
    );
    assert_eq!(
        observed.pointer("/services/0/healthy_replicas"),
        Some(&Value::Null)
    );
}
