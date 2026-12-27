#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::nexus::{PublicLaneValidatorRecord, PublicLaneValidatorStatus};
    use iroha_model_base::metadata::Metadata;

    #[test]
    fn mcp_inflight_dispatch_limit_default_is_nonzero() {
        assert_eq!(ToriiMcp::default().max_inflight_dispatches.get(), 32);
    }

    #[test]
    fn first_release_labels_are_exact_and_alias_free() {
        assert_eq!(LaneProfile::parse_label("core"), Some(LaneProfile::Core));
        assert_eq!(LaneProfile::parse_label("home"), Some(LaneProfile::Home));
        for label in ["CORE", " home", "unknown"] {
            assert_eq!(LaneProfile::parse_label(label), None, "{label:?}");
        }

        assert_eq!(GasLiquidity::from_str("tier1"), Ok(GasLiquidity::Tier1));
        for label in ["deep", "tier1-deep", "TIER1", " tier1"] {
            assert!(GasLiquidity::from_str(label).is_err(), "{label:?}");
        }
        assert_eq!(GasVolatility::from_str("stable"), Ok(GasVolatility::Stable));
        for label in ["calm", "STABLE", "stable "] {
            assert!(GasVolatility::from_str(label).is_err(), "{label:?}");
        }

        assert_eq!(NoritoRpcStage::parse("ga"), Some(NoritoRpcStage::Ga));
        for label in ["general", "general_availability", "GA", " ga"] {
            assert_eq!(NoritoRpcStage::parse(label), None, "{label:?}");
        }

        assert_eq!(
            ToriiMcpProfile::parse("read_only"),
            Some(ToriiMcpProfile::ReadOnly)
        );
        for label in ["readonly", "read-only", "write", "ops", "OPERATOR"] {
            assert_eq!(ToriiMcpProfile::parse(label), None, "{label:?}");
        }
    }

    #[test]
    #[should_panic(expected = "inrou.enabled requires soracloud_runtime.production_mode = true")]
    fn soracloud_actual_posture_rejects_nonproduction_inrou() {
        let mut runtime = SoracloudRuntime {
            production_mode: false,
            ..SoracloudRuntime::default()
        };
        runtime.inrou.enabled = true;
        runtime.inrou.portable_vm_uid = NonZeroU32::new(70_000);
        runtime.inrou.portable_vm_gid = NonZeroU32::new(70_000);
        runtime.inrou.trusted_guest_artifact = Some(SoraPublishedInrouGuestImageArtifactV1 {
            manifest_digest_hex: "31".repeat(32),
            content_cid: "bafyr6ibrgeytcmjrgeytcmjrgeytcmjrgeytcmjrgeytcmjrgeytcmjrge".to_owned(),
        });

        runtime.assert_runtime_posture();
    }

    #[test]
    fn sora_profile_keeps_logical_lanes_in_the_universal_dataspace() {
        let lanes = sora_lane_catalog();
        let lane_bindings: Vec<_> = lanes
            .lanes()
            .iter()
            .map(|lane| (lane.alias.as_str(), lane.dataspace_id, lane.visibility))
            .collect();
        assert_eq!(
            lane_bindings,
            [
                ("core", DataSpaceId::UNIVERSAL, LaneVisibility::Public),
                ("governance", DataSpaceId::UNIVERSAL, LaneVisibility::Public),
                ("zk", DataSpaceId::UNIVERSAL, LaneVisibility::Public),
            ],
            "logical governance and zk lanes must keep universal's public disclosure class"
        );

        let dataspaces = sora_dataspace_catalog();
        assert!(
            matches!(dataspaces.entries(), [entry]
                if entry.id == DataSpaceId::UNIVERSAL && entry.alias == "universal"),
            "the shared Sora profile should expose exactly the universal physical dataspace"
        );

        let routing = sora_routing_policy();
        assert!(
            routing.rules.iter().all(|rule| {
                matches!(rule.lane.as_u32(), 1 | 2)
                    && rule.dataspace == Some(DataSpaceId::UNIVERSAL)
            }),
            "governance and zk routing rules must select lanes within universal"
        );
    }

    #[test]
    fn nexus_consensus_policy_digest_is_stable_across_replayed_topology_progress() {
        let baseline = Nexus::default();
        let expected = nexus_consensus_policy_digest(&baseline, Some(&baseline.fees))
            .expect("valid default policy");
        let mut progressed = baseline.clone();
        progressed.autoscale.last_transition_height = 42;
        progressed.lane_catalog = LaneCatalog::new(
            NonZeroU32::new(2).expect("nonzero lane bound"),
            vec![
                LaneConfigMetadata::default(),
                LaneConfigMetadata {
                    id: LaneId::new(1),
                    alias: "elastic-lane-1".to_owned(),
                    ..LaneConfigMetadata::default()
                },
            ],
        )
        .expect("valid progressed lane catalog");
        progressed.lane_config = LaneConfig::from_catalog(&progressed.lane_catalog);
        assert_eq!(
            nexus_consensus_policy_digest(&progressed, Some(&progressed.fees))
                .expect("valid progressed policy"),
            expected,
            "height-local topology progress must not lock a lagging peer out of block sync"
        );
    }
    #[test]
    fn nexus_consensus_policy_digest_keeps_configured_dataspaces_during_runtime_addition() {
        let baseline = Nexus::default();
        assert_eq!(
            baseline.configured_dataspace_catalog,
            baseline.dataspace_catalog
        );
        let expected = nexus_consensus_policy_digest(&baseline, Some(&baseline.fees))
            .expect("valid baseline policy");
        let mut expanded = baseline.clone();
        expanded.dataspace_catalog = DataSpaceCatalog::new(vec![
            DataSpaceMetadata::default(),
            DataSpaceMetadata {
                id: DataSpaceId::new(3_023_328_293_465_740_382),
                alias: "public".to_owned(),
                description: None,
                fault_tolerance: 1,
            },
        ])
        .expect("valid committed dataspace addition");
        assert_eq!(
            expanded.configured_dataspace_catalog,
            baseline.dataspace_catalog
        );
        assert_eq!(
            nexus_consensus_policy_digest(&expanded, Some(&expanded.fees))
                .expect("valid expanded runtime policy"),
            expected,
            "committed runtime geometry does not rewrite the immutable execution policy"
        );
        expanded.configured_dataspace_catalog = expanded.dataspace_catalog.clone();
        assert_ne!(
            nexus_consensus_policy_digest(&expanded, Some(&expanded.fees))
                .expect("valid different configured policy"),
            expected,
            "a local baseline addition must remain execution-policy drift"
        );
    }
    #[test]
    fn nexus_consensus_policy_digest_binds_configured_lane_catalog() {
        let baseline = Nexus::default();
        let expected = nexus_consensus_policy_digest(&baseline, Some(&baseline.fees))
            .expect("valid default policy");
        let mut different_genesis = baseline;
        different_genesis.configured_lane_catalog = LaneCatalog::new(
            NonZeroU32::new(2).expect("nonzero lane bound"),
            vec![
                LaneConfigMetadata::default(),
                LaneConfigMetadata {
                    id: LaneId::new(1),
                    alias: "configured-lane-1".to_owned(),
                    ..LaneConfigMetadata::default()
                },
            ],
        )
        .expect("valid configured lane catalog");
        assert_ne!(
            nexus_consensus_policy_digest(&different_genesis, Some(&different_genesis.fees))
                .expect("valid different configured policy"),
            expected,
            "validators configured with different genesis lane catalogs must not share a policy digest"
        );
    }
    #[test]
    fn nexus_consensus_policy_digest_excludes_operational_paths_and_worker_timing() {
        let baseline = Nexus::default();
        let expected = nexus_consensus_policy_digest(&baseline, Some(&baseline.fees))
            .expect("valid default policy");
        let mut operational_drift = baseline;
        operational_drift.registry.manifest_directory = Some(PathBuf::from("/srv/lane-manifests"));
        operational_drift.registry.cache_directory = Some(PathBuf::from("/var/cache/lanes"));
        operational_drift.registry.poll_interval = Duration::from_secs(17);
        operational_drift.compliance.policy_dir = Some(PathBuf::from("/srv/lane-policies"));
        assert_eq!(
            nexus_consensus_policy_digest(&operational_drift, Some(&operational_drift.fees))
                .expect("valid operational drift"),
            expected,
            "filesystem placement and local worker cadence must not partition validators"
        );
    }

    #[test]
    fn frozen_private_settlement_v1_matches_original_commitment_bytes_and_position() {
        // Independently encoded from the declarations/defaults at 90ea8ea33b, using
        // norito.md: little-endian scalars/u64 counts and compact field/element lengths.
        // This literal was not captured from the implementation under test.
        let expected = hex::decode(concat!(
            "02010002ff0008201c00000000000008b00400000000000008b004000000000000",
            "08b0040000000000001c0400000000000000040010000004004000000400000100",
            "0400000400080000800000000000080000100000000000080000400000000000",
            "0840420f0000000000040001000008000000c0000000000201000b0100000000000000020100",
        ))
        .unwrap();
        assert_eq!(
            NexusConsensusAtomicPrivateSettlementV1::frozen_v1().encode(),
            expected,
            "the signed V1 baseline cannot follow current defaults"
        );

        let nexus = Nexus::default();
        let preimage = nexus_consensus_policy_preimage_with_runtime_policies(
            &nexus,
            Some(&nexus.fees),
            None,
            None,
        )
        .unwrap();
        let mut remaining = preimage.as_slice();
        let mut fields = Vec::new();
        while !remaining.is_empty() {
            let (len, prefix) = norito::core::read_len_from_slice_with_flags(remaining, 0x02)
                .expect("canonical V1 field prefix");
            let (field, rest) = remaining[prefix..].split_at(len);
            fields.push(field);
            remaining = rest;
        }
        assert_eq!(fields.len(), 21, "the original V1 field count is frozen");
        assert_eq!(
            fields[11], expected,
            "private settlement stays after AXT and before governance"
        );
    }

    /// Split one canonical V1 record into the payloads of its length-prefixed fields.
    fn v1_fields(mut remaining: &[u8]) -> Vec<&[u8]> {
        let mut fields = Vec::new();
        while !remaining.is_empty() {
            let (len, prefix) = norito::core::read_len_from_slice_with_flags(remaining, 0x02)
                .expect("canonical V1 field prefix");
            let (field, rest) = remaining[prefix..].split_at(len);
            fields.push(field);
            remaining = rest;
        }
        fields
    }

    #[test]
    fn frozen_quota_slots_v1_match_original_commitment_bytes_and_position() {
        // Independently encoded from the first-release defaults (64 GiB and 16 384 chunks per
        // uploaded model, 1 024 ingests and 64 GiB per account and quota window) using
        // norito.md: each field is a compact length followed by its little-endian scalar. These
        // literals were not captured from the implementation under test.
        let uploaded_models = hex::decode("0800000000100000000400400000").unwrap();
        let ingest_count = hex::decode("0004000000000000").unwrap();
        let ingest_bytes = hex::decode("0000000010000000").unwrap();
        let nexus = Nexus::default();
        let preimage = nexus_consensus_policy_preimage_with_runtime_policies(
            &nexus,
            Some(&nexus.fees),
            None,
            None,
        )
        .unwrap();
        let fields = v1_fields(&preimage);
        assert_eq!(fields.len(), 21, "the original V1 field count is frozen");
        assert_eq!(
            fields[8], uploaded_models,
            "the uploaded-model slots stay after shared leases and before endorsement"
        );
        let da = v1_fields(fields[20]);
        assert_eq!(da.len(), 17, "the original V1 DA field count is frozen");
        assert_eq!(
            da[7], ingest_count,
            "the ingest count slot follows the window"
        );
        assert_eq!(
            da[8], ingest_bytes,
            "the ingest byte slot follows the count"
        );

        // The Nexus/AMX context carries the same two DA slots, as protocol-fixed fields.
        use iroha_data_model::nexus::{NexusAmxContextFieldOriginV1, nexus_amx_context_fields_v1};
        let context = sumeragi_nexus_amx_context_preimage(
            &nexus,
            Some(&nexus.fees),
            &Pipeline::default(),
            &[],
            &[],
        );
        let fields = nexus_amx_context_fields_v1(&context).expect("canonical context");
        for (path, value) in [
            ("nexus.da.ingest_quota_max_count_per_account", "1024"),
            ("nexus.da.ingest_quota_max_bytes_per_account", "68719476736"),
        ] {
            let field = fields
                .iter()
                .find(|field| field.path == path)
                .unwrap_or_else(|| panic!("{path} is a context field"));
            assert_eq!(field.value, value, "{path}");
            assert_eq!(
                field.origin,
                NexusAmxContextFieldOriginV1::Genesis,
                "{path}"
            );
        }
        let slots = NexusConsensusQuotaSlotsV1::FROZEN;
        assert_eq!(slots.max_plaintext_bytes_per_model, 64 << 30);
        assert_eq!(slots.max_chunk_count_per_model, 16_384);
        assert_eq!(slots.ingest_quota_max_count_per_account, 1_024);
        assert_eq!(slots.ingest_quota_max_bytes_per_account, 64 << 30);
    }

    #[test]
    fn private_sidecar_capacity_does_not_change_payment_consensus_identity() {
        let baseline = Nexus::default();
        let pipeline = Pipeline::default();
        let policy = nexus_consensus_policy_digest(&baseline, Some(&baseline.fees)).unwrap();
        let amx =
            sumeragi_nexus_amx_context_hash(&baseline, Some(&baseline.fees), &pipeline, &[], &[]);
        let mut records = baseline.clone();
        records.atomic_private_settlement.sidecar_max_records = NonZeroU32::new(1).unwrap();
        let mut bytes = baseline.clone();
        bytes.atomic_private_settlement.sidecar_max_total_bytes = NonZeroU64::new(1).unwrap();
        let mut sponsor_records = baseline.clone();
        sponsor_records
            .atomic_private_settlement
            .sidecar_max_unbound_records_per_sponsor = NonZeroU32::new(1).unwrap();
        let mut sponsor_bytes = baseline.clone();
        sponsor_bytes
            .atomic_private_settlement
            .sidecar_max_unbound_bytes_per_sponsor = NonZeroU64::new(1).unwrap();
        let mut inflight = baseline.clone();
        inflight.atomic_private_settlement.max_inflight_requests = NonZeroU32::new(1).unwrap();
        let mut inflight_per_account = baseline;
        inflight_per_account
            .atomic_private_settlement
            .max_inflight_requests_per_account = NonZeroU32::new(1).unwrap();
        for (label, changed) in [
            ("record capacity", records),
            ("byte capacity", bytes),
            ("per-sponsor record quota", sponsor_records),
            ("per-sponsor byte quota", sponsor_bytes),
            ("in-flight request bound", inflight),
            ("per-account in-flight bound", inflight_per_account),
        ] {
            assert_eq!(
                nexus_consensus_policy_digest(&changed, Some(&changed.fees)).unwrap(),
                policy,
                "local private sidecar {label} must not alter payment consensus identity"
            );
            assert_eq!(
                sumeragi_nexus_amx_context_hash(&changed, Some(&changed.fees), &pipeline, &[], &[]),
                amx,
                "local private sidecar {label} must not alter AMX authority"
            );
        }
    }

    #[test]
    fn nexus_consensus_policy_digest_excludes_lane_operator_metadata() {
        let mut left = Nexus::default();
        let mut left_lane = LaneConfigMetadata {
            description: Some("left operator note".to_owned()),
            ..LaneConfigMetadata::default()
        };
        left_lane
            .metadata
            .insert("operator.owner".to_owned(), "left".to_owned());
        left.configured_lane_catalog = LaneCatalog::new(
            NonZeroU32::new(1).expect("non-zero lane bound"),
            vec![left_lane],
        )
        .expect("valid configured catalog");

        let mut right = left.clone();
        let mut right_lane = right.configured_lane_catalog.lanes()[0].clone();
        right_lane.description = Some("right operator note".to_owned());
        right_lane
            .metadata
            .insert("operator.owner".to_owned(), "right".to_owned());
        right.configured_lane_catalog = LaneCatalog::new(
            NonZeroU32::new(1).expect("non-zero lane bound"),
            vec![right_lane],
        )
        .expect("valid configured catalog");

        assert_eq!(
            nexus_consensus_policy_digest(&left, Some(&left.fees)).expect("valid left policy"),
            nexus_consensus_policy_digest(&right, Some(&right.fees)).expect("valid right policy"),
            "lane descriptions and operator metadata must not partition validators"
        );

        let mut functional = right;
        let mut functional_lane = functional.configured_lane_catalog.lanes()[0].clone();
        functional_lane.scheduler = Some(iroha_data_model::nexus::LaneSchedulerPolicy::new(
            Some(std::num::NonZeroU64::new(2048).expect("positive capacity")),
            None,
        ));
        functional.configured_lane_catalog = LaneCatalog::new(
            NonZeroU32::new(1).expect("non-zero lane bound"),
            vec![functional_lane],
        )
        .expect("valid configured catalog");
        assert_ne!(
            nexus_consensus_policy_digest(&left, Some(&left.fees)).expect("valid left policy"),
            nexus_consensus_policy_digest(&functional, Some(&functional.fees))
                .expect("valid functional policy"),
            "typed scheduler policy must partition validators"
        );
    }
    #[test]
    fn nexus_consensus_policy_digest_changes_for_each_decision_policy_family() {
        let baseline = Nexus::default();
        let expected = nexus_consensus_policy_digest(&baseline, Some(&baseline.fees))
            .expect("valid default policy");
        let mut threshold_drift = baseline.clone();
        threshold_drift.autoscale.scale_out_latency_ratio = f64::from_bits(
            threshold_drift
                .autoscale
                .scale_out_latency_ratio
                .to_bits()
                .saturating_add(1),
        );
        assert_ne!(
            nexus_consensus_policy_digest(&threshold_drift, Some(&threshold_drift.fees))
                .expect("valid threshold drift"),
            expected,
            "exact f64 policy bits must be committed"
        );
        let mut routing_drift = baseline.clone();
        routing_drift.routing_policy.rules.push(LaneRoutingRule {
            lane: LaneId::SINGLE,
            dataspace: Some(DataSpaceId::UNIVERSAL),
            matcher: LaneRoutingMatcher {
                instruction: Some("transfer".to_owned()),
                ..LaneRoutingMatcher::default()
            },
        });
        assert_ne!(
            nexus_consensus_policy_digest(&routing_drift, Some(&routing_drift.fees))
                .expect("valid routing drift"),
            expected
        );
        let mut staking_drift = baseline.clone();
        staking_drift.staking.public_validator_mode = LaneValidatorMode::AdminManaged;
        assert_ne!(
            nexus_consensus_policy_digest(&staking_drift, Some(&staking_drift.fees))
                .expect("valid staking drift"),
            expected
        );
        let mut committee_drift = baseline;
        committee_drift.endorsement.quorum = committee_drift.endorsement.quorum.saturating_add(1);
        assert_ne!(
            nexus_consensus_policy_digest(&committee_drift, Some(&committee_drift.fees))
                .expect("valid committee drift"),
            expected
        );
    }
    #[test]
    fn nexus_consensus_policy_digest_changes_for_execution_and_da_policy_drift() {
        let baseline = Nexus::default();
        let expected = nexus_consensus_policy_digest(&baseline, Some(&baseline.fees))
            .expect("valid default policy");
        let mut dataspace_drift = baseline.clone();
        dataspace_drift.configured_dataspace_catalog =
            DataSpaceCatalog::new(vec![DataSpaceMetadata {
                fault_tolerance: 2,
                ..DataSpaceMetadata::default()
            }])
            .expect("valid dataspace committee drift");
        assert_ne!(
            nexus_consensus_policy_digest(&dataspace_drift, Some(&dataspace_drift.fees))
                .expect("valid dataspace drift"),
            expected,
            "dataspace fault tolerance changes the 3f+1 lane committee"
        );
        let mut dataspace_id_drift = baseline.clone();
        dataspace_id_drift.configured_dataspace_catalog =
            DataSpaceCatalog::new(vec![DataSpaceMetadata {
                id: DataSpaceId::new(7),
                ..DataSpaceMetadata::default()
            }])
            .expect("valid dataspace identifier catalog");
        assert_ne!(
            nexus_consensus_policy_digest(&dataspace_id_drift, Some(&dataspace_id_drift.fees))
                .expect("digest does not perform cross-catalog validation"),
            expected,
            "dataspace identities used for committee lookup must be committed"
        );
        let mut fee_drift = baseline.clone();
        fee_drift.fees.per_byte_fee = Quantity::from(123_456_u32);
        assert_ne!(
            nexus_consensus_policy_digest(&fee_drift, Some(&fee_drift.fees))
                .expect("valid fee drift"),
            expected
        );
        let mut axt_drift = baseline.clone();
        axt_drift.axt.max_clock_skew_ms = axt_drift.axt.max_clock_skew_ms.saturating_add(1);
        assert_ne!(
            nexus_consensus_policy_digest(&axt_drift, Some(&axt_drift.fees))
                .expect("valid AXT drift"),
            expected
        );
        let mut commit_drift = baseline.clone();
        commit_drift.commit.window_slots =
            NonZeroU16::new(commit_drift.commit.window_slots.get().saturating_add(1))
                .expect("nonzero commit window");
        assert_ne!(
            nexus_consensus_policy_digest(&commit_drift, Some(&commit_drift.fees))
                .expect("valid commit drift"),
            expected
        );
        let mut da_drift = baseline;
        da_drift.da.sample_size_max =
            NonZeroU16::new(da_drift.da.sample_size_max.get().saturating_add(1))
                .expect("nonzero DA sample size");
        assert_ne!(
            nexus_consensus_policy_digest(&da_drift, Some(&da_drift.fees)).expect("valid DA drift"),
            expected
        );
    }
    #[test]
    fn nexus_validator_modes_and_capacity_are_signed_by_both_consensus_projections() {
        let baseline = Nexus::default();
        let pipeline = Pipeline::default();
        let baseline_policy =
            nexus_consensus_policy_digest(&baseline, Some(&baseline.fees)).unwrap();
        let baseline_amx =
            sumeragi_nexus_amx_context_hash(&baseline, Some(&(baseline).fees), &pipeline, &[], &[]);
        let mut public = baseline.clone();
        public.staking.public_validator_mode = LaneValidatorMode::AdminManaged;
        let mut restricted = baseline.clone();
        restricted.staking.restricted_validator_mode = LaneValidatorMode::StakeElected;
        let mut capacity = baseline;
        capacity.staking.max_validators = NonZeroU32::new(33).unwrap();
        for (label, changed) in [
            ("public mode", public),
            ("restricted mode", restricted),
            ("capacity", capacity),
        ] {
            assert_ne!(
                nexus_consensus_policy_digest(&changed, Some(&changed.fees)).unwrap(),
                baseline_policy,
                "{label}"
            );
            assert_ne!(
                sumeragi_nexus_amx_context_hash(
                    &changed,
                    Some(&(changed).fees),
                    &pipeline,
                    &[],
                    &[]
                ),
                baseline_amx,
                "{label}"
            );
        }
    }
    #[test]
    fn nexus_consensus_policy_digest_canonicalizes_dataspace_catalog_order() {
        let universal = DataSpaceMetadata::default();
        let settlement = DataSpaceMetadata {
            id: DataSpaceId::new(7),
            alias: "settlement".to_owned(),
            description: None,
            fault_tolerance: 2,
        };
        let left = Nexus {
            configured_dataspace_catalog: DataSpaceCatalog::new(vec![
                universal.clone(),
                settlement.clone(),
            ])
            .expect("valid dataspace catalog"),
            ..Nexus::default()
        };
        let mut right = left.clone();
        right.configured_dataspace_catalog = DataSpaceCatalog::new(vec![settlement, universal])
            .expect("valid reordered dataspace catalog");
        assert_eq!(
            nexus_consensus_policy_digest(&left, Some(&left.fees)).expect("valid left policy"),
            nexus_consensus_policy_digest(&right, Some(&right.fees)).expect("valid right policy"),
            "catalog iteration order is not a committee policy input"
        );
    }
    #[test]
    fn nexus_consensus_policy_digest_uses_typed_endorsement_committee_set() {
        let first = KeyPair::try_from_seed(vec![0x41; 32], Algorithm::Ed25519)
            .expect("derive first committee key")
            .public_key()
            .clone();
        let second = KeyPair::try_from_seed(vec![0x42; 32], Algorithm::Ed25519)
            .expect("derive second committee key")
            .public_key()
            .clone();
        let mut left = Nexus::default();
        left.endorsement.committee_keys =
            BTreeSet::from([second.clone(), first.clone(), first.clone()]);
        left.endorsement.quorum = 2;
        let mut right = left.clone();
        right.endorsement.committee_keys = BTreeSet::from([first.clone(), second]);

        assert_eq!(
            nexus_consensus_policy_digest(&left, Some(&left.fees)).expect("valid left policy"),
            nexus_consensus_policy_digest(&right, Some(&right.fees)).expect("valid right policy"),
            "the typed endorsement committee set has one canonical policy projection"
        );

        let replacement = KeyPair::try_from_seed(vec![0x43; 32], Algorithm::Ed25519)
            .expect("derive replacement committee key")
            .public_key()
            .clone();
        right.endorsement.committee_keys = BTreeSet::from([first, replacement]);
        assert_ne!(
            nexus_consensus_policy_digest(&left, Some(&left.fees)).expect("valid left policy"),
            nexus_consensus_policy_digest(&right, Some(&right.fees)).expect("valid changed policy"),
            "changing the canonical endorsement committee set must change the policy digest"
        );
    }
    #[test]
    fn nexus_consensus_policy_digest_rejects_non_finite_autoscale_ratio() {
        let mut nexus = Nexus::default();
        nexus.autoscale.scale_in_utilization_ratio = f64::NAN;
        assert!(matches!(
            nexus_consensus_policy_digest(&nexus, Some(&nexus.fees)),
            Err(NexusConsensusPolicyDigestError::InvalidRatio {
                field: "nexus.autoscale.scale_in_utilization_ratio",
                ..
            })
        ));
    }
    #[test]
    fn nexus_consensus_policy_digest_requires_and_binds_loaded_compliance_policy_set() {
        let mut nexus = Nexus::default();
        nexus.compliance.enabled = true;
        assert_eq!(
            nexus_consensus_policy_digest(&nexus, Some(&nexus.fees)),
            Err(NexusConsensusPolicyDigestError::MissingCompliancePolicyDigest)
        );
        let left = nexus_consensus_policy_digest_with_compliance(
            &nexus,
            Some(&nexus.fees),
            Some([0x11; 32]),
        )
        .expect("bound compliance policy set");
        let right = nexus_consensus_policy_digest_with_compliance(
            &nexus,
            Some(&nexus.fees),
            Some([0x12; 32]),
        )
        .expect("bound compliance policy set");
        assert_ne!(left, right);
    }
    #[test]
    fn nexus_consensus_policy_digest_binds_loaded_lane_manifest_policy_set() {
        let nexus = Nexus::default();
        let left = nexus_consensus_policy_digest_with_runtime_policies(
            &nexus,
            Some(&nexus.fees),
            None,
            Some([0x21; 32]),
        )
        .expect("bound lane manifest policy set");
        let right = nexus_consensus_policy_digest_with_runtime_policies(
            &nexus,
            Some(&nexus.fees),
            None,
            Some([0x22; 32]),
        )
        .expect("bound lane manifest policy set");
        assert_ne!(left, right);
    }
    #[test]
    fn nexus_policy_preimage_is_exact_digest_source_under_ambient_layout_changes() {
        const DOMAIN: &[u8] = b"iroha:nexus:consensus-policy:v1\0";
        let nexus = Nexus::default();
        let compliance = None;
        let manifests = Some([0x31; 32]);
        let preimage = nexus_consensus_policy_preimage_with_runtime_policies(
            &nexus,
            Some(&nexus.fees),
            compliance,
            manifests,
        )
        .expect("canonical Nexus preimage");
        let digest = nexus_consensus_policy_digest_with_runtime_policies(
            &nexus,
            Some(&nexus.fees),
            compliance,
            manifests,
        )
        .expect("Nexus digest");
        assert_eq!(
            digest,
            <[u8; 32]>::from(Hash::new_from_chunks(&[DOMAIN, preimage.as_slice()]))
        );
        let _ambient = norito::core::DecodeFlagsGuard::enter(0);
        assert_eq!(
            nexus_consensus_policy_preimage_with_runtime_policies(
                &nexus,
                Some(&nexus.fees),
                compliance,
                manifests
            )
            .expect("ambient-independent preimage"),
            preimage
        );
        assert_eq!(
            nexus_consensus_policy_digest_with_runtime_policies(
                &nexus,
                Some(&nexus.fees),
                compliance,
                manifests
            )
            .expect("ambient-independent digest"),
            digest
        );
    }
    #[test]
    fn original_fee_payload_borrow_preserves_owned_option_and_record_bytes() {
        use iroha_data_model::block::consensus::RootFeePolicy;
        use norito::core::{DecodeFlagsGuard, PayloadRef, SerializePayload, serialize_to_buffer};

        #[derive(Encode)]
        struct OwnedFees {
            fees: Option<RootFeePolicy>,
        }
        #[derive(Encode)]
        struct BorrowedFees<'a> {
            fees: Option<PayloadRef<'a, RootFeePolicy>>,
        }

        for present in [false, true] {
            let owned = OwnedFees {
                fees: present.then(|| Nexus::default().fees),
            };
            let borrowed = BorrowedFees {
                fees: owned.fees.as_ref().map(PayloadRef),
            };
            if let (Some(original), Some(view)) = (&owned.fees, &borrowed.fees) {
                assert!(std::ptr::eq(original, view.0));
                assert_eq!(view.encoded_len_hint(), original.encoded_len_hint());
                assert_eq!(view.encoded_len_exact(), original.encoded_len_exact());
            }
            assert_eq!(borrowed.fees.encode(), owned.fees.encode());
            assert_eq!(borrowed.encode(), owned.encode());
            assert_eq!(
                borrowed.fees.encoded_len_hint(),
                owned.fees.encoded_len_hint()
            );
            assert_eq!(
                borrowed.fees.encoded_len_exact(),
                owned.fees.encoded_len_exact()
            );
            for flags in [0, norito::core::default_encode_flags()] {
                let _flags = DecodeFlagsGuard::enter(flags);
                let mut actual = Vec::new();
                let mut expected = Vec::new();
                serialize_to_buffer(&borrowed, &mut actual).unwrap();
                serialize_to_buffer(&owned, &mut expected).unwrap();
                assert_eq!(actual, expected, "present={present}, flags={flags}");
            }
        }
        assert_eq!(None::<PayloadRef<'_, RootFeePolicy>>.encode(), [0]);
    }

    #[test]
    fn nexus_policy_requires_explicit_original_fees_and_preserves_absence() {
        let nexus = Nexus::default();
        let original = nexus.fees.clone();
        let manifests = Some([0x31; 32]);
        let digest = nexus_consensus_policy_digest_with_runtime_policies(
            &nexus,
            Some(&original),
            None,
            manifests,
        )
        .unwrap();
        let absent =
            nexus_consensus_policy_digest_with_runtime_policies(&nexus, None, None, manifests)
                .unwrap();
        assert_ne!(
            absent, digest,
            "absence differs from a present authored fee schedule"
        );
        let mut local_drift = nexus.clone();
        local_drift.fees.per_byte_fee = Quantity::from(812_u32);
        local_drift
            .fees
            .successful_claim_fee_exempt_authorities
            .clear();
        assert_eq!(
            nexus_consensus_policy_digest_with_runtime_policies(
                &local_drift,
                Some(&original),
                None,
                manifests,
            )
            .unwrap(),
            digest,
            "local fee recipe is not a substitute for original authority",
        );
        assert_eq!(
            nexus_consensus_policy_digest_with_runtime_policies(
                &local_drift,
                None,
                None,
                manifests,
            )
            .unwrap(),
            absent,
            "pre-genesis absence must not materialize local defaults",
        );
        let mut changed = original.clone();
        changed.per_gas_unit_fee = Quantity::from(99_u32);
        assert_ne!(
            nexus_consensus_policy_digest_with_runtime_policies(
                &nexus,
                Some(&changed),
                None,
                manifests,
            )
            .unwrap(),
            digest,
            "the supplied complete original policy is bound",
        );
        let flags = norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
        assert_eq!(
            Some(norito::core::PayloadRef(&original)).encode(),
            Some(original.clone()).encode(),
            "borrowed and owned optional monetary codec relations agree"
        );
        assert_eq!(
            None::<norito::core::PayloadRef<'_, iroha_data_model::block::consensus::RootFeePolicy>>
                .encode(),
            None::<iroha_data_model::block::consensus::RootFeePolicy>.encode()
        );
        drop(flags);
    }

    #[test]
    fn nexus_amx_binds_one_original_fee_policy_without_local_or_address_context() {
        use iroha_data_model::{
            account::address::ChainDiscriminantGuard,
            nexus::{decode_nexus_amx_context_v1, tag},
        };
        let nexus = Nexus::default();
        let pipeline = Pipeline::default();
        let mut original = nexus.fees.clone();
        original
            .successful_claim_fee_exempt_authorities
            .try_insert(original.fee_sink_account_id.clone())
            .unwrap();
        original
            .successful_claim_fee_exempt_authorities
            .try_insert(original.sponsor_vault_custody_account_id.clone())
            .unwrap();
        assert_eq!(original.successful_claim_fee_exempt_authorities.len(), 2);
        let original_preimage =
            sumeragi_nexus_amx_context_preimage(&nexus, Some(&original), &pipeline, &[], &[]);
        let absent = sumeragi_nexus_amx_context_preimage(&nexus, None, &pipeline, &[], &[]);
        assert_ne!(original_preimage, absent);
        decode_nexus_amx_context_v1(&original_preimage).unwrap();
        decode_nexus_amx_context_v1(&absent).unwrap();
        let mut local_drift = nexus.clone();
        local_drift.fees.per_byte_fee = Quantity::from(812_u32);
        local_drift
            .fees
            .successful_claim_fee_exempt_authorities
            .clear();
        assert_eq!(
            sumeragi_nexus_amx_context_preimage(&local_drift, Some(&original), &pipeline, &[], &[]),
            original_preimage
        );
        assert_eq!(
            sumeragi_nexus_amx_context_preimage(&local_drift, None, &pipeline, &[], &[]),
            absent
        );
        let mut changed = original.clone();
        changed.per_gas_unit_fee = Quantity::from(99_u32);
        assert_ne!(
            sumeragi_nexus_amx_context_preimage(&nexus, Some(&changed), &pipeline, &[], &[]),
            original_preimage
        );
        let field = tag::ROOT_FEE_POLICY.as_bytes();
        let offsets: Vec<_> = original_preimage
            .windows(field.len())
            .enumerate()
            .filter_map(|(i, bytes)| (bytes == field).then_some(i))
            .collect();
        assert_eq!(offsets.len(), 1);
        let length_offset = offsets[0] + field.len();
        let length = usize::try_from(u64::from_le_bytes(
            original_preimage[length_offset..length_offset + 8]
                .try_into()
                .unwrap(),
        ))
        .unwrap();
        let value = &original_preimage[length_offset + 8..length_offset + 8 + length];
        let _flags = norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
        assert_eq!(value, Some(norito::core::PayloadRef(&original)).encode());
        assert_eq!(
            value,
            Some(original.clone()).encode(),
            "the AMX fee field keeps the owned canonical Option payload"
        );
        for chain in [0, 369, 753, 65535] {
            let _address = ChainDiscriminantGuard::enter(chain);
            let _ambient = norito::core::DecodeFlagsGuard::enter(0);
            assert_eq!(
                sumeragi_nexus_amx_context_preimage(&nexus, Some(&original), &pipeline, &[], &[]),
                original_preimage,
                "typed fee custody and canonical layout ignore author rendering context"
            );
            assert_eq!(
                sumeragi_nexus_amx_context_hash(&nexus, Some(&original), &pipeline, &[], &[]),
                Hash::new(&original_preimage)
            );
        }
    }

    fn execution_policy_hash(config: &Root) -> [u8; 32] {
        execution_policy_digest_v1(
            &config.common.chain,
            &config.pipeline,
            &config.oracle,
            &config.fraud_monitoring,
            &config.gov,
            &config.content,
            &config.settlement,
            [0x11; 32],
            [0x22; 32],
        )
    }
    #[test]
    fn frozen_runtime_provenance_v1_matches_original_commitment_bytes() {
        // Independently encoded from the five ordered fields at 90ea8ea33b and its
        // Optional/false/false/empty/zero baseline. Values retain their original types:
        // u8, bool, bool, Vec<Vec<u8>>, u64, wrapped in the named V1 field sequence.
        let expected = concat!(
            "0500000000000000362b2a676f7665726e616e63652e72756e74696d655f757067",
            "726164655f70726f76656e616e63652e6d6f6465090100000000000000013e3332",
            "676f7665726e616e63652e72756e74696d655f757067726164655f70726f76656e",
            "616e63652e726571756972655f73626f6d090100000000000000003e3332676f76",
            "65726e616e63652e72756e74696d655f757067726164655f70726f76656e616e63",
            "652e726571756972655f736c736109010000000000000000483635676f7665726e",
            "616e63652e72756e74696d655f757067726164655f70726f76656e616e63652e74",
            "7275737465645f7369676e65727310080000000000000000000000000000004c3a",
            "39676f7665726e616e63652e72756e74696d655f757067726164655f70726f7665",
            "6e616e63652e7369676e61747572655f7468726573686f6c641008000000000000",
            "000000000000000000",
        );
        let mut policy = ExecutionPolicyFieldsV1::default();
        policy.push_frozen_runtime_provenance_v1();
        assert_eq!(hex::encode(policy.fields.encode()), expected);
    }
    #[test]
    fn frozen_parliament_tle_signer_binding_v1_keeps_its_absent_signed_slots() {
        // Independently encoded from the three signed V1 slots of the deleted signer
        // binding: each value is an absent option of its original type (String, u64 and
        // [u8; 32]), which is what a node without that signer always committed.
        let expected = concat!(
            "03000000000000004c4140676f7665726e616e63652e7061726c69616d656e745f",
            "746c655f7061727469616c5f72656c656173655f7369676e65725f70726f766964",
            "65725f68616e646c65090100000000000000004e4342676f7665726e616e63652e",
            "7061726c69616d656e745f746c655f7061727469616c5f72656c656173655f7369",
            "676e65725f70726f76696465725f7265766973696f6e0901000000000000000053",
            "4847676f7665726e616e63652e7061726c69616d656e745f746c655f7061727469",
            "616c5f72656c656173655f7369676e65725f70726f76696465725f706f6c696379",
            "5f64696765737409010000000000000000",
        );
        let mut policy = ExecutionPolicyFieldsV1::default();
        policy.push_frozen_parliament_tle_signer_binding_v1();
        assert_eq!(hex::encode(policy.fields.encode()), expected);
    }
    #[test]
    fn frozen_quarantine_tx_budget_v1_keeps_its_signed_slot_name() {
        // Independently encoded from the signed V1 slot at a34b1e7a60: the name
        // `pipeline.quarantine_tx_max_cycles` (33 bytes) with a u64 zero budget, the
        // protocol default that Taira's signed genesis binds. Renaming the slot to the
        // gas field's name moved every signed genesis's execution digest.
        let expected = concat!(
            "0100000000000000342221706970656c696e652e71756172616e74696e655f7478",
            "5f6d61785f6379636c65731008000000000000000000000000000000",
        );
        let mut policy = ExecutionPolicyFieldsV1::default();
        policy.push_frozen_quarantine_tx_budget_v1(0);
        assert_eq!(hex::encode(policy.fields.encode()), expected);

        // The slot still binds the budget's value.
        let baseline = super::sora_profile_tests::minimal_root();
        let mut changed = baseline.clone();
        changed.pipeline.quarantine_tx_max_gas =
            changed.pipeline.quarantine_tx_max_gas.saturating_add(1);
        assert_ne!(
            execution_policy_hash(&changed),
            execution_policy_hash(&baseline),
            "the quarantine gas cap must change the execution-policy identity"
        );
    }

    #[test]
    fn local_crypto_generation_and_backend_choices_cannot_change_execution_policy_digest() {
        let baseline = super::sora_profile_tests::minimal_root();
        let expected = execution_policy_hash(&baseline);
        let mut changed = baseline.clone();
        changed.crypto.default_hash = "sm3-256".to_owned();
        changed.crypto.sm2_distid_default = "another local generation DistID".to_owned();
        changed.crypto.enable_sm_openssl_preview = !changed.crypto.enable_sm_openssl_preview;
        changed.crypto.sm_intrinsics = SmIntrinsicsPolicy::ForceDisable;
        assert_eq!(execution_policy_hash(&changed), expected);
    }

    #[test]
    fn execution_policy_binds_parliament_tle_limits() {
        let baseline = super::sora_profile_tests::minimal_root();
        let expected = execution_policy_hash(&baseline);
        let check = |field, alter: fn(&mut Governance)| {
            let mut changed = baseline.clone();
            alter(&mut changed.gov);
            assert_ne!(execution_policy_hash(&changed), expected, "{field}");
        };
        check("session lifetime", |gov| {
            gov.parliament_tle_key_lifecycle.session_lifetime_blocks += 1;
        });
        check("fresh ballots", |gov| {
            gov.parliament_tle_key_lifecycle
                .max_fresh_ballots_per_session += 1;
        });
    }

    #[test]
    fn execution_policy_binds_governance_sequences_as_stored_in_state() {
        let mut baseline = super::sora_profile_tests::minimal_root();
        let first = Hash::new("first");
        let second = Hash::new("second");
        let viral = &mut baseline.gov.viral_incentives;
        viral.deny_uaids = vec![
            UniversalAccountId::from_hash(first),
            UniversalAccountId::from_hash(second),
        ];
        viral.deny_binding_digests = vec![first, second];
        let telemetry = &mut baseline.gov.sorafs_telemetry;
        let account = viral.incentive_pool_account.clone();
        telemetry.submitters = vec![account.clone()];
        let provider = ProviderId::new([1; 32]);
        telemetry
            .per_provider_submitters
            .insert(provider, vec![account.clone()]);

        let expected = execution_policy_hash(&baseline);
        let mut changed = baseline.clone();
        changed.gov.viral_incentives.deny_uaids.reverse();
        assert_ne!(execution_policy_hash(&changed), expected, "UAID order");
        let mut changed = baseline.clone();
        changed.gov.viral_incentives.deny_binding_digests.reverse();
        assert_ne!(execution_policy_hash(&changed), expected, "digest order");
        let mut changed = baseline.clone();
        changed
            .gov
            .sorafs_telemetry
            .submitters
            .push(account.clone());
        assert_ne!(execution_policy_hash(&changed), expected, "submitter count");
        let mut changed = baseline;
        changed
            .gov
            .sorafs_telemetry
            .per_provider_submitters
            .get_mut(&provider)
            .unwrap()
            .push(account);
        assert_ne!(
            execution_policy_hash(&changed),
            expected,
            "provider submitter count"
        );
    }

    #[test]
    fn execution_policy_digest_binds_every_process_local_decision_family() {
        let baseline = super::sora_profile_tests::minimal_root();
        let expected = execution_policy_hash(&baseline);
        let assert_changed = |label: &str, changed: Root| {
            assert_ne!(
                execution_policy_hash(&changed),
                expected,
                "{label} must change the execution-policy identity"
            );
        };
        let mut changed = baseline.clone();
        changed.common.chain = ChainId::from("another-chain");
        assert_changed("chain identity", changed);
        let mut changed = baseline.clone();
        changed.pipeline.overlay_max_bytes = changed.pipeline.overlay_max_bytes.saturating_add(1);
        assert_changed("pipeline validity policy", changed);
        let mut changed = baseline.clone();
        changed.oracle.history_depth =
            NonZeroUsize::new(changed.oracle.history_depth.get().saturating_add(1))
                .expect("nonzero history depth");
        assert_changed("oracle execution policy", changed);
        let mut changed = baseline.clone();
        changed.fraud_monitoring.policy.enabled = !changed.fraud_monitoring.policy.enabled;
        assert_changed("fraud admission policy", changed);
        let mut changed = baseline.clone();
        changed.gov.plain_voting_enabled = !changed.gov.plain_voting_enabled;
        assert_changed("governance execution policy", changed);
        let mut changed = baseline.clone();
        changed.gov.max_active_referenda =
            NonZeroU32::new(changed.gov.max_active_referenda.get().saturating_add(1))
                .expect("incremented referendum cap remains nonzero");
        assert_changed("active-referendum cardinality policy", changed);
        let mut changed = baseline.clone();
        changed.gov.max_lock_owners_per_referendum = NonZeroU32::new(
            changed
                .gov
                .max_lock_owners_per_referendum
                .get()
                .saturating_add(1),
        )
        .expect("incremented lock-owner cap remains nonzero");
        assert_changed("per-referendum lock-owner cardinality policy", changed);
        let mut changed = baseline.clone();
        changed.gov.parliament_sortition_pulse_delay_blocks = changed
            .gov
            .parliament_sortition_pulse_delay_blocks
            .saturating_add(1);
        assert_changed("Parliament sortition pulse-delay policy", changed);
        let mut changed = baseline.clone();
        changed.gov.parliament_timed_ovn.release_delay_blocks = changed
            .gov
            .parliament_timed_ovn
            .release_delay_blocks
            .saturating_add(1);
        assert_changed("Parliament timed-OVN height policy", changed);
        let mut changed = baseline.clone();
        changed.gov.parliament_timed_ovn.opening_phase_blocks = changed
            .gov
            .parliament_timed_ovn
            .opening_phase_blocks
            .saturating_add(1);
        assert_changed("Parliament timed-OVN opening policy", changed);
        let mut changed = baseline.clone();
        changed.gov.parliament_public_finding_phase_blocks = changed
            .gov
            .parliament_public_finding_phase_blocks
            .saturating_add(1);
        assert_changed("Parliament public-finding deadline policy", changed);
        let mut changed = baseline.clone();
        changed.gov.sorafs_pin_policy.max_global_manifests = changed
            .gov
            .sorafs_pin_policy
            .max_global_manifests
            .saturating_add(1);
        assert_changed("SoraFS pin resource policy", changed);
        let mut changed = baseline.clone();
        changed.content.max_files = changed.content.max_files.saturating_add(1);
        assert_changed("content admission policy", changed);
        let mut changed = baseline;
        changed.settlement.router.epsilon_bps =
            changed.settlement.router.epsilon_bps.saturating_add(1);
        assert_changed("settlement execution policy", changed);
        let fixed = super::sora_profile_tests::minimal_root();
        for (label, nexus, zk) in [
            ("Nexus runtime policy", [0x12; 32], [0x22; 32]),
            ("ZK runtime policy", [0x11; 32], [0x23; 32]),
        ] {
            assert_ne!(
                execution_policy_digest_v1(
                    &fixed.common.chain,
                    &fixed.pipeline,
                    &fixed.oracle,
                    &fixed.fraud_monitoring,
                    &fixed.gov,
                    &fixed.content,
                    &fixed.settlement,
                    nexus,
                    zk,
                ),
                execution_policy_hash(&fixed),
                "{label} must change the execution-policy identity"
            );
        }
    }

    #[test]
    fn execution_policy_digest_binds_every_oracle_economics_field() {
        let baseline = super::sora_profile_tests::minimal_root();
        let expected = execution_policy_hash(&baseline);
        let alternate_asset = AssetDefinitionId::derive_from_components(
            DomainId::parse_fully_qualified("security.audit")
                .expect("valid alternate asset domain"),
            Name::from_str("alternate").expect("valid alternate asset name"),
        );
        let alternate_account = baseline.oracle.economics.slash_receiver.clone();
        assert_ne!(
            alternate_account, baseline.oracle.economics.reward_pool,
            "the default protocol custody accounts must remain distinct"
        );

        let assert_changed = |label: &str, changed: Root| {
            assert_ne!(
                execution_policy_hash(&changed),
                expected,
                "oracle economics field `{label}` must change the execution-policy identity"
            );
        };
        let add_one = |value: &Quantity| {
            value
                .try_add(&Quantity::one())
                .expect("test quantity remains representable")
        };

        let mut changed = baseline.clone();
        changed.oracle.economics.reward_asset = alternate_asset.clone();
        assert_changed("reward_asset", changed);
        let mut changed = baseline.clone();
        changed.oracle.economics.reward_pool = alternate_account.clone();
        assert_changed("reward_pool", changed);
        let mut changed = baseline.clone();
        changed.oracle.economics.reward_amount = add_one(&changed.oracle.economics.reward_amount);
        assert_changed("reward_amount", changed);
        let mut changed = baseline.clone();
        changed.oracle.economics.slash_asset = alternate_asset.clone();
        assert_changed("slash_asset", changed);
        let mut changed = baseline.clone();
        changed.oracle.economics.slash_receiver = baseline.oracle.economics.reward_pool.clone();
        assert_changed("slash_receiver", changed);
        let mut changed = baseline.clone();
        changed.oracle.economics.slash_outlier_amount =
            add_one(&changed.oracle.economics.slash_outlier_amount);
        assert_changed("slash_outlier_amount", changed);
        let mut changed = baseline.clone();
        changed.oracle.economics.slash_error_amount =
            add_one(&changed.oracle.economics.slash_error_amount);
        assert_changed("slash_error_amount", changed);
        let mut changed = baseline.clone();
        changed.oracle.economics.slash_no_show_amount =
            add_one(&changed.oracle.economics.slash_no_show_amount);
        assert_changed("slash_no_show_amount", changed);
        let mut changed = baseline.clone();
        changed.oracle.economics.dispute_bond_asset = alternate_asset;
        assert_changed("dispute_bond_asset", changed);
        let mut changed = baseline.clone();
        changed.oracle.economics.dispute_bond_amount =
            add_one(&changed.oracle.economics.dispute_bond_amount);
        assert_changed("dispute_bond_amount", changed);
        let mut changed = baseline.clone();
        changed.oracle.economics.dispute_reward_amount =
            add_one(&changed.oracle.economics.dispute_reward_amount);
        assert_changed("dispute_reward_amount", changed);
        let mut changed = baseline;
        changed.oracle.economics.frivolous_slash_amount =
            add_one(&changed.oracle.economics.frivolous_slash_amount);
        assert_changed("frivolous_slash_amount", changed);
    }
    #[test]
    fn execution_policy_digest_excludes_only_result_preserving_operational_drift() {
        let mut baseline = super::sora_profile_tests::minimal_root();
        baseline
            .fraud_monitoring
            .policy
            .missing_assessment_permitted = true;
        let expected = execution_policy_hash(&baseline);
        let mut operational = baseline;
        operational.pipeline.workers = operational.pipeline.workers.saturating_add(1);
        operational.pipeline.parallel_overlay = !operational.pipeline.parallel_overlay;
        operational.pipeline.parallel_apply = !operational.pipeline.parallel_apply;
        operational.pipeline.gpu_key_bucket = !operational.pipeline.gpu_key_bucket;
        operational.pipeline.cache_size = operational.pipeline.cache_size.saturating_add(1);
        operational.pipeline.ivm_prover_threads =
            operational.pipeline.ivm_prover_threads.saturating_add(1);
        operational.pipeline.signature_batch_max_ed25519 = operational
            .pipeline
            .signature_batch_max_ed25519
            .saturating_add(1);
        operational.pipeline.debug_trace_tx_eval = !operational.pipeline.debug_trace_tx_eval;
        operational.crypto.enable_sm_openssl_preview =
            !operational.crypto.enable_sm_openssl_preview;
        operational.fraud_monitoring.request_timeout += Duration::from_millis(1);
        // Missing-assessment permission is semantic and is never a transport setting.
        operational.gov.alias_frontier_telemetry = !operational.gov.alias_frontier_telemetry;
        operational.gov.debug_trace_pipeline = !operational.gov.debug_trace_pipeline;
        operational.content.limits.max_requests_per_second = NonZeroU32::new(
            operational
                .content
                .limits
                .max_requests_per_second
                .get()
                .saturating_add(1),
        )
        .expect("nonzero gateway limit");
        operational.content.pow.difficulty_bits =
            operational.content.pow.difficulty_bits.saturating_add(1);
        assert_eq!(
            execution_policy_hash(&operational),
            expected,
            "worker, cache, accelerator, tracing, transport, and gateway drift must not partition validators"
        );
    }
    #[test]
    fn viral_incentives_default_survives_chain_override() {
        let _chain = iroha_data_model::account::address::ChainDiscriminantGuard::enter(777);
        let defaults = ViralIncentives::default();
        assert_eq!(
            defaults.incentive_pool_account,
            crate::parameters::defaults::governance::slash_receiver_account_id()
        );
        assert_eq!(
            defaults.escrow_account,
            crate::parameters::defaults::governance::slash_receiver_account_id()
        );
    }
    #[test]
    fn sorafs_telemetry_policy_default_has_no_implicit_submitters() {
        let _chain = iroha_data_model::account::address::ChainDiscriminantGuard::enter(777);
        let defaults = SorafsTelemetryPolicy::default();
        assert!(defaults.submitters.is_empty());
    }
    #[test]
    fn sumeragi_default_nexus_amx_hash_is_stable() {
        let profile = crate::profile::Profile::compiled(crate::profile::ProfileId::IrohaDevV1)
            .expect("complete authored staking recipe");
        assert_eq!(
            profile.genesis_recipe().public_lane_staking.stake_asset_id,
            profile.genesis_recipe().root_fees.fee_asset_id,
            "recommended authored staking and fees must use the canonical XOR asset",
        );
        let hash = sumeragi_nexus_amx_context_hash(
            &Nexus::default(),
            Some(&(Nexus::default()).fees),
            &Pipeline::default(),
            &[],
            &[],
        );
        assert_eq!(
            hex::encode(hash.as_ref()),
            "0f524245a416a9044c2906bcafb878c696d62012bee955357877cb9e87d94e17",
        );
        assert_eq!(
            <[u8; 32]>::from(hash),
            iroha_data_model::block::consensus::RECOMMENDED_NEXUS_AMX_CONTEXT_HASH,
            "data-model genesis defaults must track the canonical config projection",
        );
    }
    #[test]
    fn native_capture_uses_the_signed_global_fee_schedule() {
        use iroha_data_model::{
            block::{consensus::SumeragiRootScope, decode_framed_signed_block},
            sumeragi_finality::authenticated_genesis,
        };
        let nexus = Nexus::default();
        let mut fees = nexus.fees.clone();
        fees.base_fee = Quantity::zero();
        fees.per_byte_fee = Quantity::zero();
        fees.per_instruction_fee = "0.001".parse().unwrap();
        fees.per_gas_unit_fee = "0.00005".parse().unwrap();
        fees.validate_for_scope(&SumeragiRootScope::Global).unwrap();
        let expected =
            sumeragi_nexus_amx_context_hash(&nexus, Some(&fees), &Pipeline::default(), &[], &[]);
        let signed = decode_framed_signed_block(include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/sumeragi/native-finality/c10-mixed/signed-genesis.nrt"
        )))
        .unwrap();
        let context = authenticated_genesis(&signed)
            .unwrap()
            .metadata()
            .sumeragi_context;
        assert_eq!(context.root_scope, SumeragiRootScope::Global);
        assert_eq!(context.nexus_amx_context_hash, <[u8; 32]>::from(expected));
    }

    #[test]
    fn sumeragi_nexus_amx_hash_canonicalizes_dataspace_catalog_order() {
        let universal = DataSpaceMetadata::default();
        let settlement = DataSpaceMetadata {
            id: DataSpaceId::new(7),
            alias: "settlement".to_owned(),
            description: Some("settlement dataspace".to_owned()),
            fault_tolerance: 2,
        };
        let left = Nexus {
            dataspace_catalog: DataSpaceCatalog::new(vec![universal.clone(), settlement.clone()])
                .expect("valid dataspace catalog"),
            ..Nexus::default()
        };
        let mut right = left.clone();
        right.dataspace_catalog = DataSpaceCatalog::new(vec![settlement, universal])
            .expect("valid reordered dataspace catalog");

        assert_eq!(
            sumeragi_nexus_amx_context_hash(
                &left,
                Some(&(left).fees),
                &Pipeline::default(),
                &[],
                &[]
            ),
            sumeragi_nexus_amx_context_hash(
                &right,
                Some(&(right).fees),
                &Pipeline::default(),
                &[],
                &[]
            ),
            "dataspace catalog iteration order must not affect the signed Nexus/AMX commitment"
        );
    }
    #[test]
    fn sumeragi_nexus_amx_hash_excludes_operator_descriptions() {
        let mut left = Nexus::default();
        let mut left_lane = LaneConfigMetadata {
            description: Some("left lane note".to_owned()),
            ..LaneConfigMetadata::default()
        };
        left_lane
            .metadata
            .insert("operator.owner".to_owned(), "left".to_owned());
        left.lane_catalog = LaneCatalog::new(
            NonZeroU32::new(1).expect("non-zero lane bound"),
            vec![left_lane],
        )
        .expect("valid lane catalog");
        let mut left_dataspace = left
            .dataspace_catalog
            .entries()
            .first()
            .expect("default dataspace")
            .clone();
        left_dataspace.description = Some("left operator note".to_owned());
        left.dataspace_catalog =
            DataSpaceCatalog::new(vec![left_dataspace]).expect("valid dataspace catalog");
        left.routing_policy.rules = vec![LaneRoutingRule {
            lane: LaneId::SINGLE,
            dataspace: Some(DataSpaceId::UNIVERSAL),
            matcher: LaneRoutingMatcher {
                description: Some("left routing note".to_owned()),
                ..LaneRoutingMatcher::default()
            },
        }];

        let mut right = left.clone();
        let mut right_lane = right.lane_catalog.lanes()[0].clone();
        right_lane.description = Some("right lane note".to_owned());
        right_lane
            .metadata
            .insert("operator.owner".to_owned(), "right".to_owned());
        right.lane_catalog = LaneCatalog::new(
            NonZeroU32::new(1).expect("non-zero lane bound"),
            vec![right_lane],
        )
        .expect("valid lane catalog");
        let mut right_dataspace = right
            .dataspace_catalog
            .entries()
            .first()
            .expect("configured dataspace")
            .clone();
        right_dataspace.description = Some("right operator note".to_owned());
        right.dataspace_catalog =
            DataSpaceCatalog::new(vec![right_dataspace]).expect("valid dataspace catalog");
        right.routing_policy.rules[0].matcher.description = Some("right routing note".to_owned());

        assert_eq!(
            sumeragi_nexus_amx_context_hash(
                &left,
                Some(&(left).fees),
                &Pipeline::default(),
                &[],
                &[]
            ),
            sumeragi_nexus_amx_context_hash(
                &right,
                Some(&(right).fees),
                &Pipeline::default(),
                &[],
                &[]
            ),
            "operator-only lane/dataspace descriptions, lane metadata, and routing descriptions must not affect consensus"
        );
    }
    #[test]
    fn sumeragi_nexus_amx_hash_canonicalizes_fee_exempt_authorities() {
        use iroha_data_model::block::consensus::RootFeeExemptions;

        let authority = |seed| {
            AccountId::new(
                KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
                    .expect("deterministic fee-exempt authority key")
                    .public_key()
                    .clone(),
            )
        };
        let authority_a = authority(1);
        let authority_b = authority(2);
        let authority_c = authority(3);
        let mut left = Nexus::default();
        left.fees.successful_claim_fee_exempt_authorities = RootFeeExemptions::try_from_iter([
            authority_b.clone(),
            authority_a.clone(),
            authority_a.clone(),
        ])
        .expect("fixture fee exemptions");
        let mut right = left.clone();
        right.fees.successful_claim_fee_exempt_authorities =
            RootFeeExemptions::try_from_iter([authority_a, authority_b])
                .expect("fixture fee exemptions");

        assert_eq!(
            sumeragi_nexus_amx_context_hash(
                &left,
                Some(&(left).fees),
                &Pipeline::default(),
                &[],
                &[]
            ),
            sumeragi_nexus_amx_context_hash(
                &right,
                Some(&(right).fees),
                &Pipeline::default(),
                &[],
                &[]
            ),
            "set order and duplicate entries must not affect the signed Nexus/AMX commitment"
        );

        right.fees.successful_claim_fee_exempt_authorities =
            RootFeeExemptions::try_from_iter([authority_c]).expect("fixture fee exemption");
        assert_ne!(
            sumeragi_nexus_amx_context_hash(
                &left,
                Some(&(left).fees),
                &Pipeline::default(),
                &[],
                &[]
            ),
            sumeragi_nexus_amx_context_hash(
                &right,
                Some(&(right).fees),
                &Pipeline::default(),
                &[],
                &[]
            ),
            "changing the canonical authority set must change the signed commitment"
        );
    }
    fn test_active_validator(seed: u8, lane: LaneId) -> GenesisActiveNexusLaneRecord {
        let peer = PeerId::new(
            KeyPair::try_from_seed(vec![seed; 32], Algorithm::BlsNormal)
                .expect("deterministic BLS test key")
                .public_key()
                .clone(),
        );
        let validator = AccountId::new(peer.public_key().clone());
        let record = PublicLaneValidatorRecord {
            lane_id: lane,
            validator: validator.clone(),
            peer_id: peer,
            stake_account: validator.clone(),
            total_stake: iroha_primitives::numeric::Quantity::from(10_u64),
            self_stake: iroha_primitives::numeric::Quantity::from(10_u64),
            metadata: Metadata::default(),
            status: PublicLaneValidatorStatus::Active,
            activation_height: 1,
            election_exit_height: None,
            deactivation_height: None,
        };
        ((lane, validator), record)
    }
    #[test]
    fn sumeragi_nexus_amx_hash_binds_every_projection_category() {
        let nexus = Nexus::default();
        let pipeline = Pipeline::default();
        let baseline =
            sumeragi_nexus_amx_context_hash(&nexus, Some(&(nexus).fees), &pipeline, &[], &[]);
        let assert_nexus_change = |label: &str, changed: Nexus| {
            assert_ne!(
                baseline,
                sumeragi_nexus_amx_context_hash(
                    &changed,
                    Some(&(changed).fees),
                    &pipeline,
                    &[],
                    &[]
                ),
                "{label} must change the signed Nexus/AMX commitment"
            );
        };
        let mut changed = nexus.clone();
        changed.lane_catalog = sora_lane_catalog();
        assert_nexus_change("lane catalog", changed);
        let mut changed = nexus.clone();
        let mut dataspace = changed.dataspace_catalog.entries()[0].clone();
        dataspace.fault_tolerance = dataspace.fault_tolerance.saturating_add(1);
        changed.dataspace_catalog =
            DataSpaceCatalog::new(vec![dataspace]).expect("valid changed dataspace catalog");
        assert_nexus_change("dataspace catalog", changed);
        let mut changed = nexus.clone();
        changed.routing_policy.default_lane = LaneId::new(1);
        assert_nexus_change("routing policy", changed);
        let mut changed = nexus.clone();
        changed.staking.max_validators = NonZeroU32::new(33).unwrap();
        assert_nexus_change("validator capacity", changed);
        let mut changed = nexus.clone();
        changed.fees.sponsor_vault_custody_account_id = AccountId::new(
            KeyPair::try_from_seed(vec![0xF5; 32], Algorithm::Ed25519)
                .expect("deterministic sponsor vault test key")
                .public_key()
                .clone(),
        );
        assert_nexus_change("fee sponsor vault custody", changed);
        let mut changed = nexus.clone();
        changed.dataspace_fee_sponsor_program_ids.insert(
            DataSpaceId::UNIVERSAL,
            FeeSponsorProgramId::new(
                changed.fees.sponsor_vault_custody_account_id.clone(),
                "default".parse().expect("valid sponsor program name"),
            ),
        );
        assert_nexus_change("dataspace sponsor program", changed);
        let mut changed = nexus.clone();
        changed.axt.max_clock_skew_ms += 1;
        assert_nexus_change("AXT policy", changed);
        let mut changed = nexus.clone();
        changed.fusion.floor_teu += 1;
        assert_nexus_change("lane fusion policy", changed);
        let mut changed = nexus.clone();
        changed.autoscale.enabled = !changed.autoscale.enabled;
        assert_nexus_change("lane autoscale policy", changed);
        let mut changed = nexus.clone();
        changed.commit.window_slots = NonZeroU16::new(changed.commit.window_slots.get() + 1)
            .expect("incremented window stays non-zero");
        assert_nexus_change("commit policy", changed);
        let mut changed = nexus.clone();
        changed.da.q_in_slot_total = NonZeroU32::new(changed.da.q_in_slot_total.get() + 1)
            .expect("incremented DA budget stays non-zero");
        assert_nexus_change("DA sampling policy", changed);
        let mut changed = nexus.clone();
        changed.da.ingest_quota_window_blocks =
            NonZeroU64::new(changed.da.ingest_quota_window_blocks.get() + 1)
                .expect("incremented DA quota window stays non-zero");
        assert_nexus_change("DA ingest quota policy", changed);
        let mut changed = nexus.clone();
        changed.da.audit.interval += Duration::from_nanos(1);
        assert_nexus_change("DA audit policy", changed);
        let mut changed = nexus.clone();
        changed.da.recovery.request_timeout += Duration::from_nanos(1);
        assert_nexus_change("DA recovery policy", changed);
        let mut changed = nexus.clone();
        changed.da.rotation.seed_tag.push('x');
        assert_nexus_change("DA rotation policy", changed);
        let mut changed_pipeline = pipeline.clone();
        changed_pipeline.amx_per_instruction_ns += 1;
        assert_ne!(
            baseline,
            sumeragi_nexus_amx_context_hash(
                &nexus,
                Some(&(nexus).fees),
                &changed_pipeline,
                &[],
                &[]
            ),
            "deterministic AMX budgets must change the signed commitment"
        );
        let active = [test_active_validator(0xA1, LaneId::SINGLE)];
        assert_ne!(
            baseline,
            sumeragi_nexus_amx_context_hash(&nexus, Some(&(nexus).fees), &pipeline, &active, &[]),
            "staged active validators must change the signed commitment"
        );
        let lifecycle = [SumeragiLaneLifecycleEntry {
            lane_id: LaneId::SINGLE,
            generation: 0,
            incarnation: Hash::new(b"sumeragi-test-incarnation"),
            activation_height: 7,
        }];
        assert_ne!(
            baseline,
            sumeragi_nexus_amx_context_hash(
                &nexus,
                Some(&(nexus).fees),
                &pipeline,
                &[],
                &lifecycle
            ),
            "lane lifecycle history must change the signed commitment"
        );
        let mut changed_generation = lifecycle;
        changed_generation[0].generation += 1;
        assert_ne!(
            sumeragi_nexus_amx_context_hash(
                &nexus,
                Some(&(nexus).fees),
                &pipeline,
                &[],
                &lifecycle
            ),
            sumeragi_nexus_amx_context_hash(
                &nexus,
                Some(&(nexus).fees),
                &pipeline,
                &[],
                &changed_generation
            ),
            "retained lane generation must be committed independently of the current catalog"
        );
        let mut changed_lifecycle = lifecycle;
        changed_lifecycle[0].activation_height += 1;
        assert_ne!(
            sumeragi_nexus_amx_context_hash(
                &nexus,
                Some(&(nexus).fees),
                &pipeline,
                &[],
                &lifecycle
            ),
            sumeragi_nexus_amx_context_hash(
                &nexus,
                Some(&(nexus).fees),
                &pipeline,
                &[],
                &changed_lifecycle
            ),
            "activation height must be committed independently of the current catalog"
        );
        let retained_with_retired_lane = [
            lifecycle[0],
            SumeragiLaneLifecycleEntry {
                lane_id: LaneId::new(7),
                generation: 3,
                incarnation: Hash::new(b"retired-lane-incarnation"),
                activation_height: 11,
            },
        ];
        assert_ne!(
            sumeragi_nexus_amx_context_hash(
                &nexus,
                Some(&(nexus).fees),
                &pipeline,
                &[],
                &lifecycle
            ),
            sumeragi_nexus_amx_context_hash(
                &nexus,
                Some(&(nexus).fees),
                &pipeline,
                &[],
                &retained_with_retired_lane,
            ),
            "retired lane lineage must remain committed after catalog removal"
        );
    }
    #[test]
    fn sumeragi_nexus_amx_hash_canonicalizes_validator_and_lineage_order() {
        let nexus = Nexus::default();
        let pipeline = Pipeline::default();
        let first = test_active_validator(0xA2, LaneId::new(1));
        let second = test_active_validator(0xA3, LaneId::SINGLE);
        let forward = [first.clone(), second.clone()];
        let reverse = [second, first];
        assert_eq!(
            sumeragi_nexus_amx_context_hash(&nexus, Some(&(nexus).fees), &pipeline, &forward, &[]),
            sumeragi_nexus_amx_context_hash(&nexus, Some(&(nexus).fees), &pipeline, &reverse, &[]),
        );
        let first_lifecycle = SumeragiLaneLifecycleEntry {
            lane_id: LaneId::new(1),
            generation: 2,
            incarnation: Hash::new(b"first-lifecycle"),
            activation_height: 3,
        };
        let second_lifecycle = SumeragiLaneLifecycleEntry {
            lane_id: LaneId::SINGLE,
            generation: 0,
            incarnation: Hash::new(b"second-lifecycle"),
            activation_height: 0,
        };
        assert_eq!(
            sumeragi_nexus_amx_context_hash(
                &nexus,
                Some(&(nexus).fees),
                &pipeline,
                &[],
                &[first_lifecycle, second_lifecycle],
            ),
            sumeragi_nexus_amx_context_hash(
                &nexus,
                Some(&(nexus).fees),
                &pipeline,
                &[],
                &[second_lifecycle, first_lifecycle],
            ),
            "retained lane-lineage input order must not affect the context commitment"
        );
    }
    /// SNS-derived identity of a fresh Taira participant dataspace.
    fn taira_dataspace_id(alias: &str) -> DataSpaceId {
        DataSpaceId::from_hash(
            &iroha_data_model::sns::NameSelectorV1::new(
                iroha_data_model::sns::DATASPACE_ALIAS_SUFFIX_ID,
                alias,
            )
            .expect("static Taira dataspace alias")
            .name_hash(),
        )
    }
    fn taira_lane(
        id: u32,
        alias: &str,
        dataspace: DataSpaceId,
        visibility: LaneVisibility,
    ) -> LaneConfigMetadata {
        LaneConfigMetadata {
            id: LaneId::new(id),
            dataspace_id: dataspace,
            alias: alias.to_owned(),
            description: Some(format!("{alias} lane")),
            visibility,
            governance: (visibility == LaneVisibility::Restricted).then(|| "parliament".to_owned()),
            storage: LaneStorageProfile::FullReplica,
            ..LaneConfigMetadata::default()
        }
    }
    /// The fresh eight-lane Taira catalog shape: universal core/governance/zk lanes, Restricted
    /// participant lanes and public test lane 5 with no account route.
    pub(super) fn taira_eight_lane_nexus() -> Nexus {
        let participants = [
            (3, "dpn", LaneVisibility::Restricted),
            (4, "is2", LaneVisibility::Restricted),
            (5, "public", LaneVisibility::Public),
            (6, "cbsi", LaneVisibility::Restricted),
            (7, "is", LaneVisibility::Restricted),
        ];
        let mut lanes = vec![
            taira_lane(0, "core", DataSpaceId::UNIVERSAL, LaneVisibility::Public),
            taira_lane(
                1,
                "governance",
                DataSpaceId::UNIVERSAL,
                LaneVisibility::Public,
            ),
            taira_lane(2, "zk", DataSpaceId::UNIVERSAL, LaneVisibility::Public),
        ];
        let mut dataspaces = vec![DataSpaceMetadata {
            fault_tolerance: 1,
            ..DataSpaceMetadata::default()
        }];
        let mut rules = vec![
            LaneRoutingRule {
                lane: LaneId::new(1),
                dataspace: Some(DataSpaceId::UNIVERSAL),
                matcher: LaneRoutingMatcher {
                    instruction: Some("governance".to_owned()),
                    ..LaneRoutingMatcher::default()
                },
            },
            LaneRoutingRule {
                lane: LaneId::new(2),
                dataspace: Some(DataSpaceId::UNIVERSAL),
                matcher: LaneRoutingMatcher {
                    instruction: Some("smartcontract::deploy".to_owned()),
                    ..LaneRoutingMatcher::default()
                },
            },
        ];
        for (index, alias, visibility) in participants {
            let id = taira_dataspace_id(alias);
            lanes.push(taira_lane(index, alias, id, visibility));
            dataspaces.push(DataSpaceMetadata {
                id,
                alias: alias.to_owned(),
                description: Some(format!("{alias} dataspace")),
                fault_tolerance: 1,
            });
            if visibility == LaneVisibility::Restricted {
                rules.push(LaneRoutingRule {
                    lane: LaneId::new(index),
                    dataspace: Some(id),
                    matcher: LaneRoutingMatcher {
                        account: Some(format!("*@{alias}")),
                        ..LaneRoutingMatcher::default()
                    },
                });
            }
        }
        let lane_catalog =
            LaneCatalog::new(NonZeroU32::new(8).expect("eight lanes"), lanes).expect("lanes");
        Nexus {
            lane_catalog: lane_catalog.clone(),
            configured_lane_catalog: lane_catalog,
            dataspace_catalog: DataSpaceCatalog::new(dataspaces.clone()).expect("dataspaces"),
            configured_dataspace_catalog: DataSpaceCatalog::new(dataspaces).expect("dataspaces"),
            routing_policy: LaneRoutingPolicy {
                default_lane: LaneId::SINGLE,
                default_dataspace: DataSpaceId::UNIVERSAL,
                rules,
            },
            ..Nexus::default()
        }
    }
    /// The universal three-lane Sora shape (core, governance, zk).
    pub(super) fn sora_three_lane_nexus() -> Nexus {
        let lanes = ["core", "governance", "zk"]
            .into_iter()
            .zip(0..)
            .map(|(alias, id)| {
                taira_lane(id, alias, DataSpaceId::UNIVERSAL, LaneVisibility::Public)
            })
            .collect();
        let lane_catalog =
            LaneCatalog::new(NonZeroU32::new(3).expect("three lanes"), lanes).expect("lanes");
        Nexus {
            lane_catalog: lane_catalog.clone(),
            configured_lane_catalog: lane_catalog,
            ..Nexus::default()
        }
    }
    pub(super) fn golden_validators() -> Vec<GenesisActiveNexusLaneRecord> {
        vec![
            test_active_validator(0xB1, LaneId::new(5)),
            test_active_validator(0xB2, LaneId::SINGLE),
        ]
    }
    pub(super) fn golden_lineage() -> Vec<SumeragiLaneLifecycleEntry> {
        (0..8_u8)
            .map(|lane| SumeragiLaneLifecycleEntry {
                lane_id: LaneId::new(u32::from(lane)),
                generation: u64::from(lane % 2),
                incarnation: Hash::new([lane; 4]),
                activation_height: 1,
            })
            .collect()
    }
    #[test]
    fn sumeragi_nexus_amx_context_golden_hashes_are_stable() {
        let pipeline = Pipeline::default();
        let taira = taira_eight_lane_nexus();
        assert_eq!(
            taira_dataspace_id("public"),
            DataSpaceId::new(3_023_328_293_465_740_382),
            "the fresh public test identity is the SNS dataspace-alias name hash"
        );
        let cases = [
            (
                "default",
                sumeragi_nexus_amx_context_hash(
                    &Nexus::default(),
                    Some(&(Nexus::default()).fees),
                    &pipeline,
                    &[],
                    &[],
                ),
                "0f524245a416a9044c2906bcafb878c696d62012bee955357877cb9e87d94e17",
            ),
            (
                "sora",
                sumeragi_nexus_amx_context_hash(
                    &sora_three_lane_nexus(),
                    Some(&(sora_three_lane_nexus()).fees),
                    &pipeline,
                    &golden_validators(),
                    &golden_lineage()[..3],
                ),
                "31b0204b6abee8aef5d6d9c5720f54a1c95e3280d9cdc69840516079c9e164bb",
            ),
            (
                "taira",
                sumeragi_nexus_amx_context_hash(
                    &taira,
                    Some(&(taira).fees),
                    &pipeline,
                    &golden_validators(),
                    &golden_lineage(),
                ),
                "b93b43c553edfe32000f6ccbf6e7b20342b5f5eb2db7887c892c203b96c73ecd",
            ),
        ];
        let mut failures = Vec::new();
        for (label, hash, expected) in cases {
            let actual = hex::encode(hash.as_ref());
            if actual != expected {
                failures.push(format!("{label}={actual}"));
            }
        }
        assert!(failures.is_empty(), "golden hashes differ: {failures:?}");
    }
    #[test]
    fn sumeragi_nexus_amx_context_preimage_decodes_to_the_projected_catalog() {
        use iroha_data_model::nexus::decode_nexus_amx_context_v1;
        let pipeline = Pipeline::default();
        for (label, nexus, validators, lineage) in [
            ("default", Nexus::default(), Vec::new(), Vec::new()),
            (
                "sora",
                sora_three_lane_nexus(),
                golden_validators(),
                golden_lineage()[..3].to_vec(),
            ),
            (
                "taira",
                taira_eight_lane_nexus(),
                golden_validators(),
                golden_lineage(),
            ),
        ] {
            let preimage = sumeragi_nexus_amx_context_preimage(
                &nexus,
                Some(&(nexus).fees),
                &pipeline,
                &validators,
                &lineage,
            );
            assert_eq!(
                Hash::new(&preimage),
                sumeragi_nexus_amx_context_hash(
                    &nexus,
                    Some(&(nexus).fees),
                    &pipeline,
                    &validators,
                    &lineage
                ),
                "{label}: the hash is the hash of the preimage"
            );
            let catalog = decode_nexus_amx_context_v1(&preimage)
                .unwrap_or_else(|error| panic!("{label}: {error}"));
            let (lane_count, lanes) = nexus.lane_catalog.consensus_projection();
            assert_eq!(catalog.lane_count(), lane_count, "{label}");
            assert_eq!(catalog.lanes(), lanes.as_slice(), "{label}");
            assert_eq!(
                catalog.dataspaces().len(),
                nexus.dataspace_catalog.entries().len(),
                "{label}"
            );
            assert_eq!(
                catalog.rules().len(),
                nexus.routing_policy.rules.len(),
                "{label}"
            );
            assert_eq!(
                (
                    catalog.autoscale().enabled(),
                    catalog.autoscale().min_lane_id(),
                    catalog.autoscale().max_lane_id_exclusive()
                ),
                (
                    nexus.autoscale.enabled,
                    nexus.autoscale.min_lane_id.get(),
                    nexus.autoscale.max_lane_id_exclusive.get()
                ),
                "{label}"
            );
        }
        let taira = taira_eight_lane_nexus();
        let catalog = decode_nexus_amx_context_v1(&sumeragi_nexus_amx_context_preimage(
            &taira,
            Some(&(taira).fees),
            &pipeline,
            &[],
            &[],
        ))
        .expect("taira catalog");
        let test_lane = catalog.lane(LaneId::new(5)).expect("public lane");
        assert_eq!(
            (
                test_lane.alias(),
                test_lane.dataspace_id(),
                test_lane.visibility()
            ),
            (
                "public",
                DataSpaceId::new(3_023_328_293_465_740_382),
                LaneVisibility::Public
            )
        );
        assert!(
            catalog
                .rules()
                .iter()
                .all(|rule| rule.lane() != LaneId::new(5)),
            "the fresh Taira catalog routes the public test lane by target data space only"
        );
    }
    /// The field-level view walks every field the writer emits, names each node value by its
    /// configuration key, and a changed node value differs in exactly that key.
    #[test]
    fn sumeragi_nexus_amx_context_fields_name_each_changed_config_key() {
        use iroha_data_model::nexus::{
            NexusAmxContextFieldOriginV1::{Genesis, NodeConfig},
            diff_nexus_amx_context_v1, nexus_amx_context_fields_v1,
        };
        let pipeline = Pipeline::default();
        let preimage = |nexus: &Nexus,
                        validators: &[GenesisActiveNexusLaneRecord],
                        lineage: &[SumeragiLaneLifecycleEntry]| {
            sumeragi_nexus_amx_context_preimage(
                nexus,
                Some(&nexus.fees),
                &pipeline,
                validators,
                lineage,
            )
        };
        for (label, nexus, validators, lineage) in [
            ("default", Nexus::default(), Vec::new(), Vec::new()),
            (
                "sora",
                sora_three_lane_nexus(),
                golden_validators(),
                golden_lineage()[..3].to_vec(),
            ),
            (
                "taira",
                taira_eight_lane_nexus(),
                golden_validators(),
                golden_lineage(),
            ),
        ] {
            let fields = nexus_amx_context_fields_v1(&preimage(&nexus, &validators, &lineage))
                .unwrap_or_else(|error| panic!("{label}: {error}"));
            let value = |path: &str| {
                fields
                    .iter()
                    .find(|field| field.path == path)
                    .map(|field| (field.origin, field.value.clone()))
            };
            assert_eq!(
                value("nexus.lane_count"),
                Some((
                    NodeConfig,
                    nexus.lane_catalog.lane_count().get().to_string()
                )),
                "{label}"
            );
            assert_eq!(
                value("nexus.fusion.exit_teu"),
                Some((NodeConfig, nexus.fusion.exit_teu.to_string())),
                "{label}"
            );
            assert_eq!(
                value("nexus.autoscale.scale_out_latency_ratio"),
                Some((
                    NodeConfig,
                    format!("{:?}", nexus.autoscale.scale_out_latency_ratio)
                )),
                "{label}"
            );
            assert_eq!(
                value("nexus.da.audit.interval_ms"),
                Some((NodeConfig, nexus.da.audit.interval.as_millis().to_string())),
                "{label}"
            );
            for dataspace in nexus.dataspace_catalog.entries() {
                assert_eq!(
                    value(&format!(
                        "nexus.dataspace_catalog[id={}].alias",
                        dataspace.id
                    )),
                    Some((NodeConfig, format!("{:?}", dataspace.alias))),
                    "{label}"
                );
            }
            for field in &fields {
                let genesis = [
                    "nexus.lane_lifecycle[",
                    "nexus.autoscale.last_transition_height",
                    "root.",
                    "staged.",
                    "pipeline.",
                    // Frozen first-release slots: the quotas are committed policy.
                    "nexus.da.ingest_quota_max_count_per_account",
                    "nexus.da.ingest_quota_max_bytes_per_account",
                ]
                .iter()
                .any(|prefix| field.path.starts_with(prefix))
                    || (field.path.starts_with("nexus.lane_catalog[")
                        && (field.path.ends_with(".version") || field.path.ends_with(".metadata")));
                let origin = if genesis { Genesis } else { NodeConfig };
                assert_eq!(field.origin, origin, "{label}: {}", field.path);
            }
        }
        let validators = golden_validators();
        let lineage = golden_lineage();
        let taira = taira_eight_lane_nexus();
        let mut node = taira.clone();
        node.fusion.exit_teu = node.fusion.exit_teu.checked_add(1).unwrap();
        node.autoscale.cooldown_blocks = node.autoscale.cooldown_blocks.checked_add(1).unwrap();
        node.da.rotation.latency_decay /= 2.0;
        let diffs = diff_nexus_amx_context_v1(
            &preimage(&taira, &validators, &lineage),
            &preimage(&node, &validators, &lineage),
        )
        .expect("both contexts come from the writer");
        assert_eq!(
            diffs
                .iter()
                .map(|diff| (diff.path.as_str(), diff.origin, diff.actual.clone()))
                .collect::<Vec<_>>(),
            [
                (
                    "nexus.fusion.exit_teu",
                    NodeConfig,
                    Some(node.fusion.exit_teu.to_string())
                ),
                (
                    "nexus.autoscale.cooldown_blocks",
                    NodeConfig,
                    Some(node.autoscale.cooldown_blocks.to_string())
                ),
                (
                    "nexus.da.rotation.latency_decay",
                    NodeConfig,
                    Some(format!("{:?}", node.da.rotation.latency_decay))
                ),
            ]
        );
    }
    /// Emit the actual default/Sora/Taira test-owner preimages without rewriting golden pins.
    /// Explicit authored fee recipes here are test inputs, never runtime policy fallbacks.
    #[test]
    #[ignore = "explicit native capture of public configuration fixtures; retain stdout"]
    fn capture_nexus_policy_and_amx_preimages() {
        let pipeline = Pipeline::default();
        let cases = [
            ("default", Nexus::default(), Vec::new(), Vec::new()),
            (
                "sora",
                sora_three_lane_nexus(),
                golden_validators(),
                golden_lineage()[..3].to_vec(),
            ),
            (
                "taira",
                taira_eight_lane_nexus(),
                golden_validators(),
                golden_lineage(),
            ),
        ];
        for (label, nexus, validators, lineage) in cases {
            // Capture the exact three AMX inputs used by the existing golden tests.
            let encoded = sumeragi_nexus_amx_context_preimage(
                &nexus,
                Some(&nexus.fees),
                &pipeline,
                &validators,
                &lineage,
            );
            let expected = sumeragi_nexus_amx_context_hash(
                &nexus,
                Some(&nexus.fees),
                &pipeline,
                &validators,
                &lineage,
            );
            assert_eq!(Hash::new(&encoded), expected);
            let record = norito::json!({
                "schema_version": 1,
                "kind": "nexus_amx",
                "case": label,
                "original_fees": "authored_test_recipe",
                "domain_hex": "",
                "encoded_hex": (hex::encode(&encoded)),
                "preimage_hex": (hex::encode(&encoded)),
                "digest_hex": (hex::encode(<[u8; 32]>::from(expected))),
                "recommended_template_hex": (hex::encode(
                    iroha_data_model::block::consensus::RECOMMENDED_NEXUS_AMX_CONTEXT_HASH
                )),
            });
            println!(
                "IROHA_CONFIG_DIGEST_CAPTURE_V1={}",
                norito::json::to_json(&record).unwrap()
            );
            // Nexus policy is a separate owner from both compiled-profile and AMX hashes.
            // Preserve the meaningful distinction between no original fees and an authored policy.
            for (fee_case, fees) in [("absent", None), ("authored", Some(&nexus.fees))] {
                let encoded =
                    nexus_consensus_policy_preimage_with_runtime_policies(&nexus, fees, None, None)
                        .unwrap();
                let expected =
                    nexus_consensus_policy_digest_with_runtime_policies(&nexus, fees, None, None)
                        .unwrap();
                let domain = b"iroha:nexus:consensus-policy:v1\0";
                let preimage = [domain.as_slice(), encoded.as_slice()].concat();
                assert_eq!(<[u8; 32]>::from(Hash::new(&preimage)), expected);
                let record = norito::json!({
                    "schema_version": 1,
                    "kind": "nexus_policy",
                    "case": (format!("{label}/{fee_case}")),
                    "original_fees": fee_case,
                    "compliance_policy": "absent",
                    "lane_manifest_policy": "absent",
                    "domain_hex": (hex::encode(domain)),
                    "encoded_hex": (hex::encode(&encoded)),
                    "preimage_hex": (hex::encode(&preimage)),
                    "digest_hex": (hex::encode(expected)),
                });
                println!(
                    "IROHA_CONFIG_DIGEST_CAPTURE_V1={}",
                    norito::json::to_json(&record).unwrap()
                );
            }
        }
    }
}
#[cfg(test)]
mod sora_profile_tests {
    use super::*;
    use iroha_config_base::toml::TomlSource;
    use iroha_data_model::nexus::{LaneCatalog, LaneConfig as LaneConfigMetadata};
    use std::num::NonZeroU32;
    use toml::Table;
    const MINIMAL_CONFIG: &str = r#"
chain = "00000000-0000-0000-0000-000000000000"
public_key = "ea01309060D021340617E9554CCBC2CF3CC3DB922A9BA323ABDF7C271FCC6EF69BE7A8DEBCA7D9E96C0F0089ABA22CDAADE4A2"
private_key = "8926201CA347641228C3B79AA43839DEDC85FA51C0E8B9B6A00F6B0D6B0423E902973F"
soranet_transport_public_key = "ed0120D9F6AEF1813164294D1D9C0662FEB9C7F7861B4DFFE385680331093DA4ABD10B"
soranet_transport_private_key = "802620134C4527B3852AE2218A8F079B301C651EAD8C7567B96BD7A9BE8DB366E46B89"
trusted_peers_pop = [
  { public_key = "ea01309060D021340617E9554CCBC2CF3CC3DB922A9BA323ABDF7C271FCC6EF69BE7A8DEBCA7D9E96C0F0089ABA22CDAADE4A2", pop_hex = "8515da750f81182aaba5c22fc9f03a01e81ed85e4495a2ca6b29a71c0c8549537e31e79cddf6ff285b9e22d0d9dc17ce0f46e7d0cf78b2ef9feab50c849a1ea8e1e4f07e966f6113faa8a999317545d9f111b8e08a7273913710b43a20b19c08" }
]

[network]
address = "addr:127.0.0.1:1337#8F78"
public_address = "addr:127.0.0.1:1337#8F78"

[torii]
address = "addr:127.0.0.1:8080#8942"

[genesis]
public_key = "ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03"
expected_hash = "hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"

[streaming]
identity_public_key = "ed01208BA62848CF767D72E7F7F4B9D2D7BA07FEE33760F79ABE5597A51520E292A0CB"
identity_private_key = "8026208F4C15E5D664DA3F13778801D23D4E89B76E94C1B94B389544168B6CB894F84F"
"#;
    pub(super) fn minimal_root() -> Root {
        let table: Table = toml::from_str(MINIMAL_CONFIG).expect("parse minimal config table");
        Root::from_toml_source(TomlSource::inline(table)).expect("load minimal config")
    }
    #[test]
    fn lifecycle_protocol_configuration_is_rejected() {
        let _baseline = minimal_root();
        for field in [
            "v2_activation_height = 42",
            "enabled = true",
            "activation_height = 42",
        ] {
            let source = format!("{MINIMAL_CONFIG}\n[lifecycle_trace]\n{field}\n");
            let error =
                Root::from_toml_source(TomlSource::inline(toml::from_str(&source).unwrap()))
                    .expect_err("local configuration cannot activate a runtime protocol");
            assert!(format!("{error:?}").contains("lifecycle_trace"));
        }
    }

    fn minimal_root_with_sorafs_admission() -> Root {
        let config = format!(
            r"{MINIMAL_CONFIG}

[sorafs.discovery.admission]
enabled = true
"
        );
        let table: Table = toml::from_str(&config).expect("parse config with SoraFS admission");
        Root::from_toml_source(TomlSource::inline(table))
            .expect("load config with valid SoraFS admission")
    }
    include!("sora_profile_discovery_disabled_test.rs");
    include!("sora_profile_runtime_tests.rs");
}
