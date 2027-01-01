//! App topology status over the same ordered storage views used by Torii.

use super::*;
use iroha_data_model::soracloud::{
    SORA_APP_INFRA_AUDIT_EVENT_VERSION_V1, SORA_APP_INFRA_MANIFEST_VERSION_V1,
    SORA_APP_INFRA_SERVICE_REF_VERSION_V1, SORA_APP_INFRA_STATE_VERSION_V1, SoraAppInfraActionV1,
    SoraAppInfraServiceRefV1,
};
use mv::storage::Storage;

fn history(
    names: &[Name],
    count: usize,
) -> (
    Storage<Name, SoraAppInfraStateV1>,
    Storage<u64, SoraAppInfraAuditEventV1>,
) {
    let signer = checked_test_keypair(7);
    let service = SoraAppInfraServiceRefV1 {
        schema_version: SORA_APP_INFRA_SERVICE_REF_VERSION_V1,
        service_name: "api".parse().expect("service name"),
        service_version: "1.0.0".to_owned(),
        service_manifest_hash: Hash::new(b"service"),
        container_manifest_hash: Hash::new(b"container"),
        execution_plane: SoraServiceExecutionPlaneV1::HttpService,
        runtime: SoraContainerRuntimeV1::Inrou,
        routes: Vec::new(),
        lease_volumes: Vec::new(),
        shard: None,
    };
    let mut states = BTreeMap::<Name, SoraAppInfraStateV1>::new();
    let mut events = Vec::new();
    // Other Soracloud operations share the global sequence, leaving gaps here.
    for (sequence, name) in (2_u64..).step_by(3).zip(names.iter().cycle()).take(count) {
        let previous = states.get(name);
        let manifest = SoraAppInfraManifestV1 {
            schema_version: SORA_APP_INFRA_MANIFEST_VERSION_V1,
            app_name: name.clone(),
            app_version: format!("1.0.{sequence}"),
            public_url: format!("https://{name}.example"),
            static_site: None,
            services: vec![service.clone()],
        };
        let state = SoraAppInfraStateV1 {
            schema_version: SORA_APP_INFRA_STATE_VERSION_V1,
            app_name: name.clone(),
            current_app_version: manifest.app_version.clone(),
            current_manifest_hash: manifest.manifest_hash(),
            revision_count: previous.map_or(1, |state| state.revision_count + 1),
            deployed_sequence: previous.map_or(sequence, |state| state.deployed_sequence),
            updated_sequence: sequence,
            manifest,
        };
        let event = SoraAppInfraAuditEventV1 {
            schema_version: SORA_APP_INFRA_AUDIT_EVENT_VERSION_V1,
            sequence,
            action: if previous.is_some() {
                SoraAppInfraActionV1::Upgrade
            } else {
                SoraAppInfraActionV1::Deploy
            },
            app_name: name.clone(),
            from_version: previous.map(|state| state.current_app_version.clone()),
            to_version: state.current_app_version.clone(),
            app_manifest_hash: state.current_manifest_hash,
            service_count: 1,
            signer: signer.public_key().clone(),
        };
        events.push((sequence, event));
        states.insert(name.clone(), state);
    }
    (states.into_iter().collect(), events.into_iter().collect())
}

#[test]
fn newest_matching_events_are_limited_after_filtering_with_global_count() {
    let zulu: Name = "zulu".parse().expect("app name");
    let alpha: Name = "alpha".parse().expect("app name");
    let (states, events) = history(&[zulu.clone(), alpha.clone()], 6);
    let states = states.view();
    let events = events.view();
    let status = |name| app_infra_status_from_tables(&states, &events, name, 2).expect("status");
    let state = |name: &Name| states.get(name).expect("app state").clone();
    let event = |sequence| events.get(&sequence).expect("audit event").clone();
    let all = status(None);
    assert_eq!(all.schema_version, CONTROL_PLANE_SCHEMA_VERSION);
    assert_eq!(all.app_count, 2);
    assert_eq!(all.apps, [state(&alpha), state(&zulu)]);
    assert_eq!(all.audit_event_count, 6);
    assert_eq!(all.recent_audit_events, [event(17), event(14)]);

    let filtered = status(Some(&zulu));
    assert_eq!(filtered.app_count, 1);
    assert_eq!(filtered.apps, [state(&zulu)]);
    assert_eq!(filtered.audit_event_count, 6);
    assert_eq!(filtered.recent_audit_events, [event(14), event(8)]);
}

#[test]
fn missing_app_is_distinct_from_an_empty_history() {
    let name = "alpha".parse().expect("app name");
    let (states, _) = history(std::slice::from_ref(&name), 1);
    let events = Storage::new();
    let states = states.view();
    let events = events.view();
    let status = app_infra_status_from_tables(&states, &events, Some(&name), MAX_AUDIT_LIMIT)
        .expect("status");
    assert_eq!(status.app_count, 1);
    assert_eq!(status.audit_event_count, 0);
    assert!(status.recent_audit_events.is_empty());
    let missing = "missing".parse().expect("app name");
    let error =
        app_infra_status_from_tables(&states, &events, Some(&missing), 1).expect_err("missing app");
    assert_eq!(error.kind, SoracloudErrorKind::NotFound);
    assert_eq!(
        error.message,
        "app `missing` not found in authoritative Soracloud app infra state"
    );
}
