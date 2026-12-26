//! Generate the fixed public catalogs for the coefficient experiment.

use super::*;
use akita_config::policy_of;
use akita_params::{zk::ZkOpeningSchedule, CommittedGroupBatchProfile, GroupCommitPhaseParams};
use akita_planner::find_zk_schedule;
use akita_zk::{CompletionFp64Aux2, CompletionFp64Z26};
use std::io::Write;

fn save<C: CommitmentConfig>(name: &str, c: &TrustedScheduleCatalog<C>) {
    let b = c.catalog().to_artifact_bytes().unwrap();
    let mut out = std::fs::File::create_new(format!("{name}.json")).unwrap();
    out.write_all(&b).unwrap();
}

pub(super) fn generate() {
    type Cfg = TestZkDense64;
    let chunk = ChunkedWitnessCfg::default_non_chunked();
    let config = AkitaZkConfig::new(2, 7, 256).unwrap();
    let sc = Cfg::committed_source_contract().unwrap();
    let mut prior: Vec<GroupCommitPhaseParams> = Vec::new();
    for (i, nv) in [25, 23, 23, 13].into_iter().enumerate() {
        let pre = if i == 3 { prior.clone() } else { Vec::new() };
        let key = ScheduleLookupKey {
            precommitteds: pre.clone(),
            ..ScheduleLookupKey::single(PolynomialGroupLayout::new(nv, 1))
        };
        let result = find_zk_schedule(
            &key,
            sc,
            &vec![sc; pre.len()],
            &policy_of::<Cfg>(chunk),
            Cfg::ring_challenge_config,
            ZkOpeningSchedule::from_config(config),
        )
        .unwrap();
        let s = result.schedule;
        let own = s.root.params.own_group().profile;
        let mut batch = pre;
        batch.push(own);
        let profiles = CommittedGroupBatchProfile::from_profiles(batch).unwrap();
        let cat = TrustedScheduleCatalog::<Cfg>::try_from_rows([(profiles, s)], chunk).unwrap();
        save(&format!("25-23-23-13-{i}"), &cat);
        prior.push(own);
    }
    let z = plan_z_catalog::<CompletionFp64Z26>(21, chunk);
    save("q64-completion-z-21", &z);
    let aux = plan_aux_catalog::<CompletionFp64Z26, CompletionFp64Aux2>(21, 21, chunk, &z);
    save("q64-completion-aux-21-21", &aux);
}
