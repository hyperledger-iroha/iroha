//! Build a checkpoint certificate from real fixture execution and an original Kura journal.

use crate::{
    state::WorldReadOnly,
    sumeragi::test_chain::{CertifiedTestChain, fixture_keys},
};
use iroha_crypto::Hash;
use iroha_data_model::{
    runtime::{
        adoption::{
            AdoptionAttestationV1,
            certificate::{
                AdoptedGenesisV1, AdoptionAuthorizationV1, AdoptionBoundaryFactsV1,
                AdoptionCertificateV1,
            },
        },
        lifecycle::{AdoptionRecordV1, committee_digest},
    },
    sumeragi_finality::{authenticated_genesis, consensus_configuration_fingerprint, core_epoch},
};

/// The importer has no H-1 execution under the selected schema. Replace only the
/// canonical native-tip envelope and retain the original ordered snapshot bytes.
pub(crate) fn snapshot(chain: &CertifiedTestChain) -> String {
    snapshot_at(chain.state())
}

/// Remove the earlier execution identity from a stopped validator's original checkpoint.
pub(crate) fn snapshot_at(state: &crate::state::State) -> String {
    use super::NativeExecutionTipSnapshot;
    let captured = crate::snapshot::CapturedStateSnapshot::capture(state).unwrap();
    let view = state.view();
    let encode = |undo| {
        let original =
            NativeExecutionTipSnapshot::from_original(*view.native_execution_tip.get(), undo);
        format!(
            r#""native_execution_tip":{}"#,
            norito::json::to_json(&original).unwrap()
        )
    };
    let before = encode(*view.native_execution_tip_predecessor.get());
    assert!(captured.as_json().contains(&before));
    captured.as_json().replacen(&before, &encode(None), 1)
}

/// Seal the fixture after changing an imported root or an explicitly reviewed boundary fact.
pub(crate) fn sign(certificate: &mut AdoptionCertificateV1) {
    sign_with(certificate, &fixture_keys())
}

/// Collect the complete original committee, including validators outside one particular QC.
pub(crate) fn sign_with(certificate: &mut AdoptionCertificateV1, keys: &[iroha_crypto::KeyPair]) {
    certificate.authorization.boundary = certificate.facts.digest().unwrap();
    certificate.record.authorization = certificate.authorization.digest().unwrap();
    let adoption = certificate.record.id().unwrap();
    certificate.statements = keys
        .iter()
        .map(|key| {
            AdoptionAttestationV1 {
                adoption,
                validator: key.public_key().clone(),
            }
            .sign(key.private_key())
            .unwrap()
        })
        .collect();
}

/// Certify the current tip of a four-validator engineering chain with no committee rotation.
pub(crate) fn certificate(chain: &CertifiedTestChain) -> AdoptionCertificateV1 {
    from_published(
        chain.state(),
        chain.genesis(),
        chain.validated_genesis().public_key(),
        chain.genesis_account(),
        &fixture_keys(),
    )
}

/// Certify the real published execution of one validator after all seats have decided H.
pub(crate) fn from_published(
    state: &crate::state::State,
    genesis: &iroha_data_model::block::SignedBlock,
    authority: &iroha_crypto::PublicKey,
    account: &iroha_data_model::account::AccountId,
    keys: &[iroha_crypto::KeyPair],
) -> AdoptionCertificateV1 {
    let height = u64::try_from(state.committed_height()).unwrap();
    let committed =
        |h| crate::sumeragi::certified_chain::committed_block(&state.view(), h).unwrap();
    let authenticated = authenticated_genesis(genesis).unwrap();
    let handshake = authenticated.metadata();
    let (epoch, root_scope) = authenticated.into_parts();
    let genesis = AdoptedGenesisV1 {
        authority: authority.clone(),
        signature: genesis.signatures().next().unwrap().signature().clone(),
        result: committed(1).result().0,
        epoch: core_epoch(&epoch).unwrap().id,
        config_fingerprint: consensus_configuration_fingerprint(genesis).unwrap(),
        handshake,
        fee_policy: iroha_genesis::signed_genesis_root_fee_policy(genesis).unwrap(),
        signing_policy: crate::with_authenticated_genesis_crypto_policy(
            genesis,
            account,
            Clone::clone,
        )
        .unwrap(),
    };
    let mut ledger_headers = Vec::new();
    let mut wire_hashes = Vec::new();
    let mut core_headers = Vec::new();
    for height in 1..=height {
        let block = committed(height);
        ledger_headers.push(block.block().header());
        wire_hashes.push(Hash::new(block.block().encode_wire().unwrap()));
        if height > 1 {
            core_headers.push(block.header().unwrap().clone());
        }
    }
    let end = committed(height);
    let qc = end.block().commit_certificate().unwrap();
    let committee: Vec<_> = end
        .commitment()
        .schedule
        .current
        .committee
        .iter()
        .map(|seat| seat.validator.public_key().clone())
        .collect();
    let mut certificate = AdoptionCertificateV1 {
        facts: AdoptionBoundaryFactsV1 {
            genesis,
            chain_id: state.chain_id_ref().clone(),
            root_scope,
            ledger_headers,
            wire_hashes,
            core_headers,
            proposal: end
                .block()
                .canonical_resultless_proposal()
                .unwrap()
                .encode_wire()
                .unwrap(),
            result_preimage: qc.result_preimage().to_vec(),
            commit_qc: norito::decode_canonical(qc.commit_qc()).unwrap(),
        },
        record: AdoptionRecordV1 {
            network: *state.network_id_ref(),
            height,
            block_hash: Hash::from(end.block_hash()).into(),
            predecessor_world_root: *end.commitment().execution.world_state_root.payload(),
            imported_state_root: *state.verify_replayed_state_commitment().unwrap().payload(),
            selection: state.world_view().runtime_selection().id().unwrap(),
            committee: committee_digest(&committee).unwrap(),
            authorization: [0; 32],
        },
        authorization: AdoptionAuthorizationV1 {
            boundary: [0; 32],
            import_evidence: Hash::new(b"fixture only: local State import").into(),
            approval: Hash::new(b"fixture only: local approval").into(),
        },
        statements: Vec::new(),
    };
    sign_with(&mut certificate, keys);
    certificate
}
