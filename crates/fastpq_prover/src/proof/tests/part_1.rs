use super::*;
use crate::{OperationKind, PublicInputs, StateTransition};

#[derive(Clone, Copy)]
enum VerifyLimit {
    Transitions,
    BatchBytes,
    ProofBytes,
    FriLayers,
    Queries,
    QueryChunkValues,
    QueryPathLen,
    FriRoundValues,
    AirRowValues,
}

impl VerifyLimit {
    fn name(self) -> &'static str {
        match self {
            Self::Transitions => "max_transitions",
            Self::BatchBytes => "max_batch_bytes",
            Self::ProofBytes => "max_proof_bytes",
            Self::FriLayers => "max_fri_layers",
            Self::Queries => "max_queries",
            Self::QueryChunkValues => "max_query_chunk_values",
            Self::QueryPathLen => "max_query_path_len",
            Self::FriRoundValues => "max_fri_round_values",
            Self::AirRowValues => "max_air_row_values",
        }
    }

    fn limits(self, max: usize) -> VerifyLimits {
        let mut limits = VerifyLimits::default();
        match self {
            Self::Transitions => limits.max_transitions = max,
            Self::BatchBytes => limits.max_batch_bytes = max,
            Self::ProofBytes => limits.max_proof_bytes = max,
            Self::FriLayers => limits.max_fri_layers = max,
            Self::Queries => limits.max_queries = max,
            Self::QueryChunkValues => limits.max_query_chunk_values = max,
            Self::QueryPathLen => limits.max_query_path_len = max,
            Self::FriRoundValues => limits.max_fri_round_values = max,
            Self::AirRowValues => limits.max_air_row_values = max,
        }
        limits
    }
}

fn annotate_batch(batch: &mut TransitionBatch) {
    batch.public_inputs.dsid = [0x11; 16];
    batch.public_inputs.slot = 42;
    batch.public_inputs.old_root = [0xAA; 32];
    batch.public_inputs.new_root = [0xBB; 32];
    batch.public_inputs.perm_root = [0xCC; 32];
    batch.public_inputs.tx_set_hash = [0xDD; 32];
}

fn sample_batch() -> TransitionBatch {
    let mut batch = TransitionBatch::new("fastpq-lane-balanced", PublicInputs::default());
    batch.push(StateTransition::new(
        b"account/alice".to_vec(),
        vec![1],
        vec![2],
        OperationKind::Mint,
    ));
    batch.push(StateTransition::new(
        b"asset/xor".to_vec(),
        vec![10, 0, 0, 0],
        vec![11, 0, 0, 0],
        OperationKind::Mint,
    ));
    batch.sort();
    annotate_batch(&mut batch);
    batch
}

fn sample_batch_with_size(rows: usize) -> TransitionBatch {
    let mut batch = TransitionBatch::new("fastpq-lane-balanced", PublicInputs::default());
    for idx in 0..rows {
        let key = format!("asset/xor/account/{idx:04}").into_bytes();
        let idx_u64 = u64::try_from(idx).expect("sample row index fits u64");
        let pre = idx_u64.to_le_bytes().to_vec();
        let post = idx_u64.wrapping_add(1).to_le_bytes().to_vec();
        let op = match idx % 3 {
            0 => OperationKind::Mint,
            1 => OperationKind::Burn,
            _ => OperationKind::MetaSet,
        };
        batch.push(StateTransition::new(key, pre, post, op));
    }
    batch.sort();
    annotate_batch(&mut batch);
    batch
}

fn sample_batch_with_permission() -> TransitionBatch {
    let mut batch = TransitionBatch::new("fastpq-lane-balanced", PublicInputs::default());
    batch.push(StateTransition::new(
        b"role/sora-admin/permission/transfer".to_vec(),
        0u64.to_le_bytes().to_vec(),
        1u64.to_le_bytes().to_vec(),
        OperationKind::RoleGrant {
            role_id: vec![0xAB; 32],
            permission_id: vec![0xCD; 32],
            epoch: 7,
        },
    ));
    batch.sort();
    annotate_batch(&mut batch);
    batch
}

fn sample_proof_with_size(rows: usize) -> (TransitionBatch, Proof) {
    sample_proof_with_size_and_limits(rows, VerifyLimits::default())
}

fn direct_proof_with_size(rows: usize) -> (TransitionBatch, Proof) {
    let prover = Prover::canonical("fastpq-lane-balanced").unwrap();
    let batch = sample_batch_with_size(rows);
    let proof = prover.prove(&batch).unwrap();
    (batch, proof)
}

fn sample_proof_with_size_and_limits(
    rows: usize,
    limits: VerifyLimits,
) -> (TransitionBatch, Proof) {
    let prover = Prover::canonical("fastpq-lane-balanced").unwrap();
    let batch = sample_batch_with_size(rows);
    let commitment = trace_commitment(&prover.params, &batch).unwrap();
    let ordering = ordering::ordering_hash(&batch).unwrap();
    let permission_hashes = collect_permission_hashes(&batch).unwrap();
    let public_io = build_public_io(&batch, ordering, permission_hashes);
    let params_version = canonical_params_version(&prover.params).unwrap();
    let artifact = prover
        .backend
        .prove(&batch, &public_io, PROTOCOL_VERSION, params_version)
        .unwrap();
    let proof = materialise_proof(commitment, public_io, artifact, params_version).unwrap();
    verify_with_limits(&batch, &proof, limits).unwrap();
    (batch, proof)
}

fn single_fri_leaf_root_and_path(
    round: usize,
    leaf_index: usize,
    values: &[u64],
) -> ([u8; 32], Vec<u64>) {
    let leaf = backend::hash_fri_chunk(round, leaf_index, values).unwrap();
    (
        field_norito::core::to_bytes(trace::merkle_root(&[leaf])),
        vec![leaf],
    )
}

fn two_fri_leaf_root_and_path(
    round: usize,
    leaf_index: usize,
    values: &[u64],
    sibling_values: &[u64],
) -> ([u8; 32], Vec<u64>) {
    let leaf = backend::hash_fri_chunk(round, leaf_index, values).unwrap();
    let sibling_index = if leaf_index == 0 { 1 } else { leaf_index - 1 };
    let sibling = backend::hash_fri_chunk(round, sibling_index, sibling_values).unwrap();
    let leaves = if leaf_index == 0 {
        vec![leaf, sibling]
    } else {
        vec![sibling, leaf]
    };
    (
        field_norito::core::to_bytes(trace::merkle_root(&leaves)),
        vec![sibling],
    )
}

fn assert_verify_rejects<F, M>(batch: &TransitionBatch, proof: &Proof, mutate: F, matches_err: M)
where
    F: FnOnce(&mut Proof),
    M: FnOnce(&Error) -> bool,
{
    let mut tampered = proof.clone();
    mutate(&mut tampered);
    let err = verify(batch, &tampered).unwrap_err();
    assert!(matches_err(&err), "unexpected verifier error: {err:?}");
}

fn target_public_io_for(batch: &TransitionBatch) -> PublicIO {
    let ordering = ordering::ordering_hash(batch).unwrap();
    let permission_hashes = collect_permission_hashes(batch).unwrap();
    build_public_io(batch, ordering, permission_hashes)
}

fn proof_over_source_trace_with_target_statement(
    prover: &Prover,
    source: &TransitionBatch,
    target: &TransitionBatch,
) -> Proof {
    let target_commitment = trace_commitment(&prover.params, target).unwrap();
    let target_public_io = target_public_io_for(target);
    let params_version = canonical_params_version(&prover.params).unwrap();
    let artifact = prover
        .backend
        .prove(source, &target_public_io, PROTOCOL_VERSION, params_version)
        .unwrap();
    materialise_proof(
        target_commitment,
        target_public_io,
        artifact,
        params_version,
    )
    .unwrap()
}

fn graft_artifact_commitments(target: &mut Proof, donor: &Proof) {
    target.trace_root = donor.trace_root;
    target.lookup_root = donor.lookup_root;
    target.air_trace_root = donor.air_trace_root;
    target.air_composition_root = donor.air_composition_root;
    target.lde_domain_size = donor.lde_domain_size;
    target.lookup_grand_product = donor.lookup_grand_product;
    target.lookup_challenge = donor.lookup_challenge;
    target.alphas = donor.alphas.clone();
    target.betas = donor.betas.clone();
    target.fri_layers = donor.fri_layers.clone();
}

fn verify_fri_query_chain_for_test(
    initial_index: usize,
    initial_value: u64,
    fri_query: &FriQueryOpening,
    fri_layers: &[[u8; 32]],
    betas: &[u64],
    fri_layer_lengths: &[usize],
    arity: u32,
) -> Result<()> {
    verify_fri_query_chain(
        fri_query,
        FriQueryVerification {
            query_pos: 0,
            initial_index,
            initial_value,
            fri_layers,
            betas,
            fri_layer_lengths,
            arity,
        },
    )
}

fn sample_backend_artifact() -> BackendArtifact {
    BackendArtifact {
        parameter: "fastpq-lane-balanced".to_owned(),
        trace_rows: 1,
        trace_root: 11,
        air_trace_root: 12,
        air_composition_root: 13,
        lookup_root: 14,
        lde_domain_size: 1,
        lookup_grand_product: 15,
        lookup_challenge: 16,
        alphas: vec![17, 18],
        fri_arity: 2,
        fri_blowup: 2,
        fri_layers: vec![19],
        fri_betas: Vec::new(),
        query_openings: vec![(0, 20)],
        query_chunks: vec![vec![20]],
        query_paths: vec![Vec::new()],
        air_openings: vec![AirConstraintOpening {
            index: 0,
            current_row: Vec::new(),
            next_row: Vec::new(),
            current_row_path: Vec::new(),
            next_row_path: Vec::new(),
            composition_value: 21,
            composition_path: Vec::new(),
        }],
        fri_query_openings: vec![FriQueryOpening {
            initial_index: 0,
            rounds: Vec::new(),
            final_index: 0,
            final_values: vec![21],
            final_merkle_path: Vec::new(),
        }],
    }
}

fn materialise_sample_artifact(artifact: BackendArtifact) -> Result<Proof> {
    materialise_proof(
        Hash::new(b"materialise-proof-test"),
        PublicIO::default(),
        artifact,
        7,
    )
}

#[test]
fn public_io_falls_back_to_derived_inputs() {
    let mut batch = TransitionBatch::new("fastpq-lane-balanced", PublicInputs::default());
    batch.public_inputs.dsid = [0x11; 16];
    batch.public_inputs.slot = 7;
    batch.public_inputs.old_root = [0xAA; 32];
    batch.public_inputs.new_root = [0xBB; 32];
    batch.push(StateTransition::new(
        b"role/sora-admin/permission/transfer".to_vec(),
        0u64.to_le_bytes().to_vec(),
        1u64.to_le_bytes().to_vec(),
        OperationKind::RoleGrant {
            role_id: vec![0xAB; 32],
            permission_id: vec![0xCD; 32],
            epoch: 7,
        },
    ));
    batch.sort();
    let ordering = ordering::ordering_hash(&batch).expect("ordering");
    let permission_hashes = collect_permission_hashes(&batch).expect("permission hashes");
    let public_io = build_public_io(&batch, ordering, permission_hashes.clone());
    assert_eq!(
        public_io.perm_root,
        perm_root_from_permission_hashes(&permission_hashes)
    );
    assert_eq!(public_io.tx_set_hash, tx_set_hash_from_ordering(&ordering));
}

#[test]
fn public_io_preserves_explicit_roots_and_hashes_claims() {
    let mut batch = TransitionBatch::new("fastpq-lane-balanced", PublicInputs::default());
    batch.public_inputs.dsid = [0x11; 16];
    batch.public_inputs.slot = 99;
    batch.public_inputs.old_root = [0x22; 32];
    batch.public_inputs.new_root = [0x33; 32];
    batch.public_inputs.perm_root = [0x44; 32];
    batch.public_inputs.tx_set_hash = [0x55; 32];
    let ordering = Hash::new(b"explicit-ordering-hash");
    let permission_hashes = vec![[0x66; 32], [0x77; 32]];

    let public_io = build_public_io(&batch, ordering, permission_hashes.clone());

    assert_eq!(public_io.dsid, batch.public_inputs.dsid);
    assert_eq!(public_io.slot, batch.public_inputs.slot);
    assert_eq!(public_io.old_root, batch.public_inputs.old_root);
    assert_eq!(public_io.new_root, batch.public_inputs.new_root);
    assert_eq!(public_io.perm_root, batch.public_inputs.perm_root);
    assert_eq!(public_io.tx_set_hash, batch.public_inputs.tx_set_hash);
    assert_eq!(
        public_io.ordering_hash,
        hash_norito::core::to_bytes(&ordering)
    );
    assert_eq!(public_io.permission_hashes, permission_hashes);
}

#[derive(Clone, Copy)]
enum PublicIoMutation {
    Dsid,
    Slot,
    OldRoot,
    NewRoot,
    PermRoot,
    TxSetHash,
    OrderingHash,
    PermissionHashes,
}

impl PublicIoMutation {
    const CASES: [(Self, &str); 8] = [
        (Self::Dsid, "verify_rejects_dsid_mutation"),
        (Self::Slot, "verify_rejects_slot_mutation"),
        (Self::OldRoot, "verify_rejects_old_root_mutation"),
        (Self::NewRoot, "verify_rejects_new_root_mutation"),
        (Self::PermRoot, "verify_rejects_perm_root_mutation"),
        (Self::TxSetHash, "verify_rejects_tx_set_hash_mutation"),
        (Self::OrderingHash, "verify_rejects_ordering_hash_mutation"),
        (
            Self::PermissionHashes,
            "verify_rejects_permission_hash_mutation",
        ),
    ];

    fn apply(self, public_io: &mut PublicIO) {
        match self {
            Self::Dsid => public_io.dsid[0] ^= 0x01,
            Self::Slot => public_io.slot = public_io.slot.wrapping_add(1),
            Self::OldRoot => public_io.old_root[0] ^= 0x01,
            Self::NewRoot => public_io.new_root[0] ^= 0x01,
            Self::PermRoot => public_io.perm_root[0] ^= 0x01,
            Self::TxSetHash => public_io.tx_set_hash[0] ^= 0x01,
            Self::OrderingHash => public_io.ordering_hash[0] ^= 0x01,
            Self::PermissionHashes => public_io.permission_hashes[0][0] ^= 0x01,
        }
    }

    fn matches_error(self, err: &Error) -> bool {
        match (self, err) {
            (Self::OrderingHash, Error::OrderingHashMismatch)
            | (Self::PermissionHashes, Error::PermissionHashMismatch) => true,
            (mutation, Error::PublicIoMismatch { field }) => {
                let expected = match mutation {
                    Self::Dsid => "dsid",
                    Self::Slot => "slot",
                    Self::OldRoot => "old_root",
                    Self::NewRoot => "new_root",
                    Self::PermRoot => "perm_root",
                    Self::TxSetHash => "tx_set_hash",
                    Self::OrderingHash | Self::PermissionHashes => return false,
                };
                *field == expected
            }
            _ => false,
        }
    }
}

#[test]
fn public_io_matcher_reports_direct_mismatches() {
    let expected = PublicIO {
        dsid: [0x11; 16],
        slot: 42,
        old_root: [0x22; 32],
        new_root: [0x33; 32],
        perm_root: [0x44; 32],
        tx_set_hash: [0x55; 32],
        ordering_hash: [0x66; 32],
        permission_hashes: vec![[0x77; 32]],
    };

    for (mutation, _case_name) in PublicIoMutation::CASES {
        let mut actual = expected.clone();
        if matches!(mutation, PublicIoMutation::PermissionHashes) {
            actual.permission_hashes.push([0x88; 32]);
        } else {
            mutation.apply(&mut actual);
        }
        let err = ensure_public_io_matches(&expected, &actual).unwrap_err();
        assert!(mutation.matches_error(&err));
    }

    ensure_public_io_matches(&expected, &expected).unwrap();
}

#[test]
fn public_io_hash_helpers_are_domain_separated() {
    assert!(is_zero_bytes(&[0u8; 32]));
    assert!(!is_zero_bytes(&[0, 0, 1]));
    assert_eq!(perm_root_from_permission_hashes(&[]), [0u8; 32]);

    let first = [[0x11; 32]];
    let second = [[0x22; 32]];
    let first_root = perm_root_from_permission_hashes(&first);
    let second_root = perm_root_from_permission_hashes(&second);
    let ordering_root = tx_set_hash_from_ordering(&Hash::new(first[0]));

    assert_ne!(first_root, [0u8; 32]);
    assert_ne!(first_root, second_root);
    assert_ne!(first_root, ordering_root);
}

#[test]
fn collect_permission_hashes_sorts_roles_and_validates_lengths() {
    let grant_role = vec![0x11; 32];
    let grant_permission = vec![0x22; 32];
    let revoke_role = vec![0x33; 32];
    let revoke_permission = vec![0x44; 32];
    let mut batch = TransitionBatch::new("fastpq-lane-balanced", PublicInputs::default());
    batch.push(StateTransition::new(
        b"z/revoke".to_vec(),
        vec![1],
        vec![2],
        OperationKind::RoleRevoke {
            role_id: revoke_role.clone(),
            permission_id: revoke_permission.clone(),
            epoch: 9,
        },
    ));
    batch.push(StateTransition::new(
        b"a/grant".to_vec(),
        vec![3],
        vec![4],
        OperationKind::RoleGrant {
            role_id: grant_role.clone(),
            permission_id: grant_permission.clone(),
            epoch: 7,
        },
    ));
    batch.push(StateTransition::new(
        b"m/mint".to_vec(),
        vec![5],
        vec![6],
        OperationKind::Mint,
    ));

    let hashes = collect_permission_hashes(&batch).unwrap();
    assert_eq!(
        hashes,
        vec![
            field_norito::core::to_bytes(
                trace::permission_hash(&grant_role, &grant_permission, 7).unwrap()
            ),
            field_norito::core::to_bytes(
                trace::permission_hash(&revoke_role, &revoke_permission, 9).unwrap()
            ),
        ]
    );

    let mut bad_role = TransitionBatch::new("fastpq-lane-balanced", PublicInputs::default());
    bad_role.push(StateTransition::new(
        b"bad-role".to_vec(),
        Vec::new(),
        Vec::new(),
        OperationKind::RoleGrant {
            role_id: vec![0xAA; 31],
            permission_id: vec![0xBB; 32],
            epoch: 1,
        },
    ));
    assert!(matches!(
        collect_permission_hashes(&bad_role),
        Err(Error::InvalidRoleIdLength { length: 31 })
    ));

    let mut bad_permission = TransitionBatch::new("fastpq-lane-balanced", PublicInputs::default());
    bad_permission.push(StateTransition::new(
        b"bad-permission".to_vec(),
        Vec::new(),
        Vec::new(),
        OperationKind::RoleRevoke {
            role_id: vec![0xAA; 32],
            permission_id: vec![0xBB; 31],
            epoch: 1,
        },
    ));
    assert!(matches!(
        collect_permission_hashes(&bad_permission),
        Err(Error::InvalidPermissionIdLength { length: 31 })
    ));
}

#[test]
fn batch_size_hint_counts_metadata_and_operation_payloads() {
    let role_id = vec![0xAA; 5];
    let permission_id = vec![0xBB; 7];
    let mut batch = TransitionBatch::new("param", PublicInputs::default());
    batch.push(StateTransition::new(
        b"key".to_vec(),
        vec![1, 2],
        vec![3, 4, 5],
        OperationKind::RoleRevoke {
            role_id: role_id.clone(),
            permission_id: permission_id.clone(),
            epoch: 99,
        },
    ));
    batch.metadata.insert("meta".to_owned(), vec![9, 8, 7]);

    let expected = "param".len()
        + "key".len()
        + 2
        + 3
        + role_id.len()
        + permission_id.len()
        + "meta".len()
        + 3;
    assert_eq!(batch_size_hint(&batch), expected);
    assert_eq!(operation_size_hint(&OperationKind::Transfer), 0);
    assert_eq!(operation_size_hint(&OperationKind::Mint), 0);
    assert_eq!(operation_size_hint(&OperationKind::Burn), 0);
    assert_eq!(operation_size_hint(&OperationKind::MetaSet), 0);
}

#[test]
fn operation_size_hint_counts_role_grant_and_revoke_payloads() {
    let role_id = vec![0x11; 3];
    let permission_id = vec![0x22; 4];
    let expected = role_id.len() + permission_id.len();

    assert_eq!(
        operation_size_hint(&OperationKind::RoleGrant {
            role_id: role_id.clone(),
            permission_id: permission_id.clone(),
            epoch: 1,
        }),
        expected
    );
    assert_eq!(
        operation_size_hint(&OperationKind::RoleRevoke {
            role_id,
            permission_id,
            epoch: 2,
        }),
        expected
    );
}

#[test]
fn fallback_roots_are_order_and_input_sensitive() {
    let first = [0x11; 32];
    let second = [0x22; 32];
    assert_ne!(
        perm_root_from_permission_hashes(&[first, second]),
        perm_root_from_permission_hashes(&[second, first])
    );
    assert_ne!(
        tx_set_hash_from_ordering(&Hash::new(b"ordering-a")),
        tx_set_hash_from_ordering(&Hash::new(b"ordering-b"))
    );
}

#[test]
fn verify_accepts_canonical_v1_roundtrip() {
    let prover = Prover::canonical("fastpq-lane-balanced").unwrap();
    let batch = sample_batch();
    let proof = prover.prove(&batch).unwrap();
    verify(&batch, &proof).unwrap();
}

#[test]
fn verify_rejects_batch_parameter_mismatch_before_replay() {
    let (mut batch, proof) = sample_proof_with_size(8);
    batch.parameter = "fastpq-lane-latency".to_owned();

    let err = verify(&batch, &proof).unwrap_err();

    assert!(matches!(
        err,
        Error::ParameterMismatch {
            expected,
            actual
        } if expected == "fastpq-lane-balanced" && actual == "fastpq-lane-latency"
    ));
}

#[test]
fn verify_rejects_known_parameter_relabelled_proof() {
    let (batch, mut proof) = sample_proof_with_size(8);
    proof.parameter = "fastpq-lane-latency".to_owned();

    let err = verify(&batch, &proof).unwrap_err();

    assert!(matches!(
        err,
        Error::ParameterMismatch {
            expected,
            actual
        } if expected == "fastpq-lane-latency" && actual == "fastpq-lane-balanced"
    ));
}

#[test]
fn canonical_prover_rejects_unknown_parameter() {
    let err = Prover::canonical("does-not-exist").unwrap_err();
    assert!(matches!(err, Error::UnknownParameter(_)));
}

#[test]
fn canonical_with_modes_rejects_unknown_parameter() {
    let err = Prover::canonical_with_modes(
        "does-not-exist",
        ExecutionMode::Cpu,
        PoseidonExecutionMode::Cpu,
    )
    .unwrap_err();
    assert!(matches!(
        err,
        Error::UnknownParameter(parameter) if parameter == "does-not-exist"
    ));
}

#[test]
fn canonical_with_execution_mode_overrides_backend() {
    let prover = Prover::canonical_with_execution_mode("fastpq-lane-balanced", ExecutionMode::Cpu)
        .expect("prover");
    assert_eq!(prover.backend.execution_mode(), ExecutionMode::Cpu);
}

#[test]
fn canonical_params_versions_track_catalogue_order() {
    let sets = Prover::canonical_parameter_sets();
    assert_eq!(sets, CANONICAL_PARAMETER_SETS.as_slice());
    for (idx, params) in sets.iter().enumerate() {
        assert_eq!(
            canonical_params_version(params),
            Some(u16::try_from(idx + 1).expect("test catalogue version fits u16"))
        );
    }

    let mut custom = sets[0];
    custom.name = "fastpq-local-test-parameter";
    assert_eq!(canonical_params_version(&custom), None);
}

#[test]
fn materialise_proof_maps_backend_artifact_fields() {
    let proof = materialise_sample_artifact(sample_backend_artifact()).unwrap();
    assert_eq!(proof.protocol_version, PROTOCOL_VERSION);
    assert_eq!(proof.params_version, 7);
    assert_eq!(proof.parameter, "fastpq-lane-balanced");
    assert_eq!(proof.trace_root, field_norito::core::to_bytes(11));
    assert_eq!(proof.air_trace_root, field_norito::core::to_bytes(12));
    assert_eq!(proof.air_composition_root, field_norito::core::to_bytes(13));
    assert_eq!(proof.lookup_root, field_norito::core::to_bytes(14));
    assert_eq!(proof.lde_domain_size, 1);
    assert_eq!(proof.lookup_grand_product, 15);
    assert_eq!(proof.lookup_challenge, 16);
    assert_eq!(proof.alphas, vec![17, 18]);
    assert_eq!(proof.betas, Vec::<u64>::new());
    assert_eq!(proof.fri_layers, vec![field_norito::core::to_bytes(19)]);
    assert_eq!(proof.queries.len(), 1);
    assert_eq!(proof.queries[0].index, 0);
    assert_eq!(proof.queries[0].value, 20);
    assert_eq!(proof.queries[0].chunk_values, vec![20]);
    assert_eq!(proof.air_openings.len(), 1);
    assert_eq!(proof.fri_queries.len(), 1);
}

#[test]
fn materialise_proof_preserves_commitment_and_public_io() {
    let commitment = Hash::new(b"explicit-materialise-commitment");
    let public_io = PublicIO {
        dsid: [0x01; 16],
        slot: 17,
        old_root: [0x02; 32],
        new_root: [0x03; 32],
        perm_root: [0x04; 32],
        tx_set_hash: [0x05; 32],
        ordering_hash: [0x06; 32],
        permission_hashes: vec![[0x07; 32], [0x08; 32]],
    };

    let proof = materialise_proof(commitment, public_io.clone(), sample_backend_artifact(), 11)
        .expect("materialise proof");

    assert_eq!(proof.commitment(), commitment);
    assert_eq!(proof.trace_commitment, commitment);
    assert_eq!(proof.public_io, public_io);
    assert_eq!(proof.params_version, 11);
}

#[test]
fn materialise_proof_preserves_multiple_query_openings_and_paths() {
    let mut artifact = sample_backend_artifact();
    artifact.query_openings.push((3, 33));
    artifact.query_chunks.push(vec![30, 31, 32, 33]);
    artifact.query_paths.push(vec![101, 102]);
    artifact.air_openings.push(AirConstraintOpening {
        index: 3,
        current_row: vec![1, 2, 3],
        next_row: vec![4, 5, 6],
        current_row_path: vec![201],
        next_row_path: vec![202],
        composition_value: 34,
        composition_path: vec![203],
    });
    artifact.fri_query_openings.push(FriQueryOpening {
        initial_index: 3,
        rounds: Vec::new(),
        final_index: 3,
        final_values: vec![33, 34, 35, 36],
        final_merkle_path: vec![204],
    });

    let proof = materialise_sample_artifact(artifact).unwrap();

    assert_eq!(proof.queries.len(), 2);
    assert_eq!(proof.queries[1].index, 3);
    assert_eq!(proof.queries[1].value, 33);
    assert_eq!(proof.queries[1].chunk_values, vec![30, 31, 32, 33]);
    assert_eq!(proof.queries[1].merkle_path, vec![101, 102]);
    assert_eq!(proof.air_openings[1].index, 3);
    assert_eq!(proof.air_openings[1].composition_path, vec![203]);
    assert_eq!(proof.fri_queries[1].final_merkle_path, vec![204]);
}

#[test]
fn materialise_proof_rejects_backend_artifact_count_mismatches() {
    let mut artifact = sample_backend_artifact();
    artifact.query_chunks.clear();
    let err = materialise_sample_artifact(artifact).unwrap_err();
    assert!(matches!(
        err,
        Error::QueryCountMismatch {
            expected: 1,
            actual: 0
        }
    ));

    let mut artifact = sample_backend_artifact();
    artifact.query_paths.clear();
    let err = materialise_sample_artifact(artifact).unwrap_err();
    assert!(matches!(
        err,
        Error::QueryCountMismatch {
            expected: 1,
            actual: 0
        }
    ));

    let mut artifact = sample_backend_artifact();
    artifact.fri_query_openings.clear();
    let err = materialise_sample_artifact(artifact).unwrap_err();
    assert!(matches!(
        err,
        Error::QueryCountMismatch {
            expected: 1,
            actual: 0
        }
    ));

    let mut artifact = sample_backend_artifact();
    artifact.air_openings.clear();
    let err = materialise_sample_artifact(artifact).unwrap_err();
    assert!(matches!(
        err,
        Error::AirOpeningCountMismatch {
            expected: 1,
            actual: 0
        }
    ));
}

#[test]
fn verify_rejects_bad_protocol_and_parameter_metadata() {
    let (batch, proof) = sample_proof_with_size(32);
    assert_verify_rejects(
        &batch,
        &proof,
        |tampered| tampered.protocol_version = PROTOCOL_VERSION.wrapping_add(1),
        |err| matches!(err, Error::UnsupportedProtocolVersion { version } if *version == PROTOCOL_VERSION + 1),
    );
    assert_verify_rejects(
        &batch,
        &proof,
        |tampered| tampered.parameter = "does-not-exist".to_owned(),
        |err| matches!(err, Error::UnknownParameter(parameter) if parameter == "does-not-exist"),
    );
}

#[test]
fn verify_rejects_malformed_commitment_root_encodings() {
    let (batch, proof) = sample_proof_with_size(32);
    assert_verify_rejects(
        &batch,
        &proof,
        |tampered| tampered.trace_root[8] = 1,
        |err| matches!(err, Error::TraceRootMismatch),
    );
    assert_verify_rejects(
        &batch,
        &proof,
        |tampered| tampered.lookup_root[8] = 1,
        |err| matches!(err, Error::LookupRootMismatch),
    );
    assert_verify_rejects(
        &batch,
        &proof,
        |tampered| tampered.air_trace_root[8] = 1,
        |err| matches!(err, Error::AirTraceRootMismatch),
    );
    assert_verify_rejects(
        &batch,
        &proof,
        |tampered| tampered.air_composition_root[8] = 1,
        |err| matches!(err, Error::AirCompositionRootMismatch),
    );
}

#[test]
fn verify_rejects_modified_roots() {
    let prover = Prover::canonical("fastpq-lane-balanced").unwrap();
    let batch = sample_batch();
    let mut proof = prover.prove(&batch).unwrap();
    proof.trace_root[0] ^= 0xAA;
    verify(&batch, &proof).unwrap_err();
}

#[test]
fn verify_rejects_valid_field_trace_root_from_other_batch() {
    let prover = Prover::canonical("fastpq-lane-balanced").unwrap();
    let batch = sample_batch_with_size(8);
    let foreign = sample_batch_with_size(9);
    let mut proof = prover.prove(&batch).unwrap();
    let foreign_proof = prover.prove(&foreign).unwrap();
    proof.trace_root = foreign_proof.trace_root;

    let err = verify(&batch, &proof).unwrap_err();

    assert!(
        matches!(err, Error::TraceRootMismatch),
        "unexpected verifier error: {err:?}"
    );
}

#[test]
fn verify_rejects_same_shape_foreign_trace_root() {
    let prover = Prover::canonical("fastpq-lane-balanced").unwrap();
    let batch = sample_batch_with_size(8);
    let mut foreign = batch.clone();
    foreign.transitions[2].post_value[0] ^= 0x5A;
    let mut proof = prover.prove(&batch).unwrap();
    let foreign_proof = prover.prove(&foreign).unwrap();
    proof.trace_root = foreign_proof.trace_root;

    let err = verify(&batch, &proof).unwrap_err();

    assert!(
        matches!(err, Error::TraceRootMismatch),
        "unexpected verifier error: {err:?}"
    );
}

#[test]
fn verify_limits_reject_before_trace_root_binding_matrix() {
    let cases = [
        (
            "verify_limits_reject_before_trace_root_binding",
            VerifyLimit::ProofBytes,
        ),
        (
            "verify_batch_size_limit_rejects_before_trace_root_binding",
            VerifyLimit::BatchBytes,
        ),
        (
            "verify_query_count_limit_rejects_before_trace_root_binding",
            VerifyLimit::Queries,
        ),
        (
            "verify_transition_limit_rejects_before_trace_root_binding",
            VerifyLimit::Transitions,
        ),
        (
            "verify_fri_layer_limit_rejects_before_trace_root_binding",
            VerifyLimit::FriLayers,
        ),
        (
            "verify_query_path_limit_rejects_before_trace_root_binding",
            VerifyLimit::QueryPathLen,
        ),
        (
            "verify_air_row_limit_rejects_before_trace_root_binding",
            VerifyLimit::AirRowValues,
        ),
        (
            "verify_fri_value_limit_rejects_before_trace_root_binding",
            VerifyLimit::FriRoundValues,
        ),
    ];

    for (_case_name, limit) in cases {
        let (batch, mut proof) = sample_proof_with_size(32);
        proof.trace_root[0] ^= 0x01;
        let err = verify_with_limits(&batch, &proof, limit.limits(0)).unwrap_err();

        assert!(
            matches!(
                err,
                Error::VerifierLimitExceeded {
                    limit: actual_limit,
                    ..
                } if actual_limit == limit.name()
            ),
            "unexpected verifier error: {err:?}"
        );
    }
}

#[test]
fn verify_zero_lde_domain_rejects_before_trace_root_binding() {
    let (batch, mut proof) = sample_proof_with_size(32);
    proof.lde_domain_size = 0;
    proof.trace_root[0] ^= 0x01;

    let err = verify(&batch, &proof).unwrap_err();

    assert!(matches!(
        err,
        Error::QueryIndexOutOfRange { index: 0, len: 0 }
    ));
}

#[test]
fn verify_protocol_version_rejects_before_trace_root_binding() {
    let (batch, mut proof) = sample_proof_with_size(8);
    proof.protocol_version = PROTOCOL_VERSION.wrapping_add(1);
    proof.trace_root[0] ^= 0xAA;

    let err = verify(&batch, &proof).unwrap_err();

    assert!(matches!(
        err,
        Error::UnsupportedProtocolVersion {
            version
        } if version == PROTOCOL_VERSION + 1
    ));
}

#[test]
fn verify_parameter_version_rejects_before_trace_root_binding() {
    let (batch, mut proof) = sample_proof_with_size(8);
    proof.params_version = proof.params_version.wrapping_add(1);
    proof.trace_root[0] ^= 0xAA;

    let err = verify(&batch, &proof).unwrap_err();

    assert!(matches!(err, Error::ParameterVersionMismatch { .. }));
}

#[test]
fn verify_parameter_mismatch_rejects_before_trace_root_binding() {
    let prover = Prover::canonical("fastpq-lane-balanced").unwrap();
    let mut batch = sample_batch();
    let mut proof = prover.prove(&batch).unwrap();
    batch.parameter = "fastpq-lane-latency".to_owned();
    proof.trace_root[0] ^= 0xAA;

    let err = verify(&batch, &proof).unwrap_err();

    assert!(matches!(
        err,
        Error::ParameterMismatch {
            expected,
            actual,
        } if expected == "fastpq-lane-balanced" && actual == "fastpq-lane-latency"
    ));
}

#[test]
fn verify_public_io_mismatch_rejects_before_trace_root_binding() {
    let prover = Prover::canonical("fastpq-lane-balanced").unwrap();
    let batch = sample_batch();
    let mut proof = prover.prove(&batch).unwrap();
    proof.public_io.slot = proof.public_io.slot.wrapping_add(1);
    proof.trace_root[0] ^= 0xAA;

    let err = verify(&batch, &proof).unwrap_err();

    assert!(matches!(err, Error::PublicIoMismatch { field: "slot" }));
}

#[test]
fn verify_rejects_commitment_mismatch_before_trace_root_binding() {
    let prover = Prover::canonical("fastpq-lane-balanced").unwrap();
    let batch = sample_batch();
    let mut proof = prover.prove(&batch).unwrap();
    proof.trace_commitment = Hash::new(b"tampered-fastpq-commitment");
    proof.trace_root[0] ^= 0xAA;

    let err = verify(&batch, &proof).unwrap_err();

    assert!(matches!(err, Error::CommitmentMismatch));
}

#[test]
fn verify_rejects_trace_root_before_malformed_deep_roots() {
    let prover = Prover::canonical("fastpq-lane-balanced").unwrap();
    let batch = sample_batch();
    let mut proof = prover.prove(&batch).unwrap();
    proof.trace_root[0] ^= 0xAA;
    proof.lookup_root[8] = 1;
    proof.air_trace_root[8] = 1;
    proof.air_composition_root[8] = 1;

    let err = verify(&batch, &proof).unwrap_err();

    assert!(
        matches!(err, Error::TraceRootMismatch),
        "unexpected verifier error: {err:?}"
    );
}

#[test]
fn verify_rejects_valid_field_lookup_root_tamper_after_trace_binding() {
    let (batch, mut proof) = sample_proof_with_size(32);
    proof.lookup_root = field_norito::core::to_bytes(42);

    let err = verify(&batch, &proof).unwrap_err();

    assert!(
        matches!(
            err,
            Error::LookupChallengeMismatch | Error::QueryMerklePathMismatch { .. }
        ),
        "unexpected verifier error: {err:?}"
    );
}

#[test]
fn verify_rejects_valid_field_air_trace_root_tamper_after_trace_binding() {
    let (batch, mut proof) = sample_proof_with_size(32);
    proof.air_trace_root = field_norito::core::to_bytes(43);

    let err = verify(&batch, &proof).unwrap_err();

    assert!(
        matches!(
            err,
            Error::FriChallengeMismatch { .. } | Error::AirMerklePathMismatch { .. }
        ),
        "unexpected verifier error: {err:?}"
    );
}

#[test]
fn verify_rejects_valid_field_air_composition_root_tamper_after_trace_binding() {
    let (batch, mut proof) = sample_proof_with_size(32);
    proof.air_composition_root = field_norito::core::to_bytes(44);

    let err = verify(&batch, &proof).unwrap_err();

    assert!(
        matches!(
            err,
            Error::FriChallengeMismatch { .. } | Error::AirMerklePathMismatch { .. }
        ),
        "unexpected verifier error: {err:?}"
    );
}

#[test]
fn verify_rejects_tampered_commitment() {
    let prover = Prover::canonical("fastpq-lane-balanced").unwrap();
    let batch = sample_batch();
    let mut proof = prover.prove(&batch).unwrap();
    proof.trace_commitment = Hash::new(b"tampered-fastpq-commitment");
    let err = verify(&batch, &proof).unwrap_err();
    assert!(matches!(err, Error::CommitmentMismatch));
}

#[test]
fn verify_rejects_relabelled_proof_from_different_batch() {
    let prover = Prover::canonical("fastpq-lane-balanced").unwrap();
    let source = sample_batch_with_size(8);
    let target = sample_batch_with_size(9);
    let mut proof = prover.prove(&source).unwrap();
    let target_proof = prover.prove(&target).unwrap();
    proof.trace_commitment = target_proof.trace_commitment;
    proof.public_io = target_proof.public_io;

    let err = verify(&target, &proof).unwrap_err();

    assert!(
        matches!(
            err,
            Error::TraceRootMismatch
                | Error::LookupRootMismatch
                | Error::AirTraceRootMismatch
                | Error::AirCompositionRootMismatch
                | Error::LookupChallengeMismatch
                | Error::FriChallengeMismatch { .. }
                | Error::QueryMismatch { .. }
                | Error::QueryMerklePathMismatch { .. }
                | Error::AirMerklePathMismatch { .. }
                | Error::AirConstraintMismatch { .. }
        ),
        "unexpected verifier error: {err:?}"
    );
}

#[test]
fn verify_rejects_self_consistent_proof_with_foreign_public_io() {
    let prover = Prover::canonical("fastpq-lane-balanced").unwrap();
    let source = sample_batch_with_size(8);
    let target = sample_batch_with_size(9);
    let proof = proof_over_source_trace_with_target_statement(&prover, &source, &target);

    let err = verify(&target, &proof).unwrap_err();

    assert!(
        matches!(err, Error::TraceRootMismatch),
        "unexpected verifier error: {err:?}"
    );
}

#[test]
fn verify_rejects_same_shape_foreign_trace_with_target_statement() {
    let prover = Prover::canonical("fastpq-lane-balanced").unwrap();
    let source = sample_batch_with_size(8);
    let mut target = source.clone();
    target.transitions[3].post_value[0] ^= 0x7F;
    let proof = proof_over_source_trace_with_target_statement(&prover, &source, &target);

    let err = verify(&target, &proof).unwrap_err();

    assert!(
        matches!(err, Error::TraceRootMismatch),
        "unexpected verifier error: {err:?}"
    );
}

#[test]
fn verify_rejects_same_transitions_with_foreign_public_inputs() {
    let prover = Prover::canonical("fastpq-lane-balanced").unwrap();
    let source = sample_batch_with_size(8);
    let mut target = source.clone();
    target.public_inputs.slot = target.public_inputs.slot.wrapping_add(1);
    target.public_inputs.dsid[0] ^= 0x5A;
    let proof = proof_over_source_trace_with_target_statement(&prover, &source, &target);

    let err = verify(&target, &proof).unwrap_err();

    assert!(
        matches!(err, Error::TraceRootMismatch),
        "unexpected verifier error: {err:?}"
    );
}

#[test]
fn verify_rejects_permission_witness_replay_with_target_statement() {
    let prover = Prover::canonical("fastpq-lane-balanced").unwrap();
    let source = sample_batch_with_permission();
    let mut target = source.clone();
    let OperationKind::RoleGrant { permission_id, .. } = &mut target.transitions[0].operation
    else {
        panic!("expected role grant transition");
    };
    permission_id[0] ^= 0x33;
    let proof = proof_over_source_trace_with_target_statement(&prover, &source, &target);

    let err = verify(&target, &proof).unwrap_err();

    assert!(
        matches!(err, Error::TraceRootMismatch),
        "unexpected verifier error: {err:?}"
    );
}

#[test]
fn verify_rejects_foreign_trace_with_grafted_target_commitments() {
    let prover = Prover::canonical("fastpq-lane-balanced").unwrap();
    let source = sample_batch_with_size(8);
    let mut target = source.clone();
    target.transitions[3].post_value[0] ^= 0x7F;
    let mut proof = proof_over_source_trace_with_target_statement(&prover, &source, &target);
    let target_proof = prover.prove(&target).unwrap();
    graft_artifact_commitments(&mut proof, &target_proof);

    let err = verify(&target, &proof).unwrap_err();

    assert!(
        matches!(
            err,
            Error::QueryMismatch { .. }
                | Error::QueryMerklePathMismatch { .. }
                | Error::AirMerklePathMismatch { .. }
                | Error::AirConstraintMismatch { .. }
        ),
        "unexpected verifier error: {err:?}"
    );
}

#[test]
fn verify_rejects_foreign_artifact_after_target_roots_are_grafted() {
    let prover = Prover::canonical("fastpq-lane-balanced").unwrap();
    let source = sample_batch_with_size(8);
    let mut target = source.clone();
    target.transitions[3].post_value[0] ^= 0x42;
    let mut proof = proof_over_source_trace_with_target_statement(&prover, &source, &target);
    let target_proof = prover.prove(&target).unwrap();
    proof.trace_root = target_proof.trace_root;
    proof.lookup_root = target_proof.lookup_root;
    proof.air_trace_root = target_proof.air_trace_root;
    proof.air_composition_root = target_proof.air_composition_root;
    proof.lde_domain_size = target_proof.lde_domain_size;

    let err = verify(&target, &proof).unwrap_err();

    assert!(
        matches!(
            err,
            Error::LookupGrandProductMismatch
                | Error::LookupChallengeMismatch
                | Error::FriChallengeMismatch { .. }
                | Error::FriLayerMismatch { .. }
                | Error::QueryMismatch { .. }
                | Error::QueryMerklePathMismatch { .. }
                | Error::AirMerklePathMismatch { .. }
                | Error::AirConstraintMismatch { .. }
        ),
        "unexpected verifier error: {err:?}"
    );
}

#[test]
fn verify_rejects_public_io_mutations_matrix() {
    for (mutation, _case_name) in PublicIoMutation::CASES {
        let prover = Prover::canonical("fastpq-lane-balanced").unwrap();
        let batch = if matches!(mutation, PublicIoMutation::PermissionHashes) {
            sample_batch_with_permission()
        } else {
            sample_batch()
        };
        let mut proof = prover.prove(&batch).unwrap();
        if matches!(mutation, PublicIoMutation::PermissionHashes) {
            assert!(
                !proof.public_io.permission_hashes.is_empty(),
                "expected at least one permission hash for mutation test"
            );
        }
        mutation.apply(&mut proof.public_io);

        let err = verify(&batch, &proof).unwrap_err();
        assert!(mutation.matches_error(&err));
    }
}

#[test]
fn verify_rejects_spoofed_permission_hashes_with_explicit_perm_root() {
    let prover = Prover::canonical("fastpq-lane-balanced").unwrap();
    let mut batch = sample_batch_with_permission();
    let spoofed_hashes = vec![[0x11; 32], [0x22; 32]];
    batch.public_inputs.perm_root = perm_root_from_permission_hashes(&spoofed_hashes);
    let mut proof = prover.prove(&batch).unwrap();
    assert_eq!(proof.public_io.perm_root, batch.public_inputs.perm_root);
    proof.public_io.permission_hashes = spoofed_hashes;

    let err = verify(&batch, &proof).unwrap_err();

    assert!(matches!(err, Error::PermissionHashMismatch));
}

#[test]
fn verify_rejects_erased_derived_public_io_roots() {
    let prover = Prover::canonical("fastpq-lane-balanced").unwrap();
    let mut batch = sample_batch_with_permission();
    batch.public_inputs.perm_root = [0; 32];
    batch.public_inputs.tx_set_hash = [0; 32];
    let proof = prover.prove(&batch).unwrap();
    assert_ne!(proof.public_io.perm_root, [0; 32]);
    assert_ne!(proof.public_io.tx_set_hash, [0; 32]);

    assert_verify_rejects(
        &batch,
        &proof,
        |tampered| tampered.public_io.perm_root = [0; 32],
        |err| matches!(err, Error::PublicIoMismatch { field: "perm_root" }),
    );
    assert_verify_rejects(
        &batch,
        &proof,
        |tampered| tampered.public_io.tx_set_hash = [0; 32],
        |err| {
            matches!(
                err,
                Error::PublicIoMismatch {
                    field: "tx_set_hash"
                }
            )
        },
    );
}

#[test]
fn verify_rejects_wrong_betas() {
    let prover = Prover::canonical("fastpq-lane-balanced").unwrap();
    let batch = sample_batch();
    let mut proof = prover.prove(&batch).unwrap();
    if let Some(beta) = proof.betas.first_mut() {
        *beta = beta.wrapping_add(1);
    }
    let err = verify(&batch, &proof).unwrap_err();
    assert!(matches!(err, Error::FriChallengeMismatch { round: 0 }));
}

#[test]
fn verify_rejects_wrong_lookup_challenge() {
    let (batch, mut proof) = direct_proof_with_size(8);
    proof.lookup_challenge = proof.lookup_challenge.wrapping_add(1);
    let err = verify(&batch, &proof).unwrap_err();
    assert!(matches!(err, Error::LookupChallengeMismatch));
}

#[test]
fn verify_rejects_wrong_lookup_grand_product() {
    let (batch, mut proof) = direct_proof_with_size(8);
    proof.lookup_grand_product = proof.lookup_grand_product.wrapping_add(1);
    let err = verify(&batch, &proof).unwrap_err();
    assert!(
        matches!(
            err,
            Error::LookupGrandProductMismatch
                | Error::FriChallengeMismatch { .. }
                | Error::QueryMismatch { .. }
                | Error::QueryMerklePathMismatch { .. }
                | Error::AirMerklePathMismatch { .. }
                | Error::AirConstraintMismatch { .. }
        ),
        "unexpected verifier error: {err:?}"
    );
}

#[test]
fn verify_rejects_modified_lookup_root() {
    let (batch, mut proof) = direct_proof_with_size(16);
    proof.lookup_root[0] ^= 0xAA;
    verify(&batch, &proof).unwrap_err();
}

#[derive(Clone, Copy)]
enum DirectProofRejection {
    FriLayerLength,
    FriLayerMutation,
    FriChallengeLength,
    QueryCount,
    QueryPermutation,
    AirPermutation,
    FriQueryPermutation,
    DuplicateQuery,
    QueryValue,
    QueryChunkValue,
    QueryMerklePath,
    AirCompositionRoot,
    AirTraceRoot,
    MissingAirChallenges,
    ExtraAirChallenges,
    AirOpeningIndex,
    AirOpeningCount,
    FinalFriMerklePath,
    ZeroLdeDomain,
    NonzeroLdeDomain,
    FriFoldedValue,
    FinalFriValue,
}

impl DirectProofRejection {
    const ALL: [Self; 22] = [
        Self::FriLayerLength,
        Self::FriLayerMutation,
        Self::FriChallengeLength,
        Self::QueryCount,
        Self::QueryPermutation,
        Self::AirPermutation,
        Self::FriQueryPermutation,
        Self::DuplicateQuery,
        Self::QueryValue,
        Self::QueryChunkValue,
        Self::QueryMerklePath,
        Self::AirCompositionRoot,
        Self::AirTraceRoot,
        Self::MissingAirChallenges,
        Self::ExtraAirChallenges,
        Self::AirOpeningIndex,
        Self::AirOpeningCount,
        Self::FinalFriMerklePath,
        Self::ZeroLdeDomain,
        Self::NonzeroLdeDomain,
        Self::FriFoldedValue,
        Self::FinalFriValue,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::FriLayerLength => "verify_rejects_fri_layer_length_mismatch",
            Self::FriLayerMutation => "verify_rejects_fri_layer_mutation",
            Self::FriChallengeLength => "verify_rejects_fri_challenge_length_mismatch",
            Self::QueryCount => "verify_rejects_query_count_mismatch",
            Self::QueryPermutation => "verify_rejects_query_opening_permutation",
            Self::AirPermutation => "verify_rejects_air_opening_permutation",
            Self::FriQueryPermutation => "verify_rejects_fri_query_permutation",
            Self::DuplicateQuery => "verify_rejects_duplicate_query_opening_with_preserved_count",
            Self::QueryValue => "verify_rejects_wrong_query_value",
            Self::QueryChunkValue => "verify_rejects_wrong_query_chunk_value",
            Self::QueryMerklePath => "verify_rejects_wrong_query_merkle_path",
            Self::AirCompositionRoot => "verify_rejects_wrong_air_composition_root",
            Self::AirTraceRoot => "verify_rejects_wrong_air_trace_root",
            Self::MissingAirChallenges => "verify_rejects_missing_air_challenges",
            Self::ExtraAirChallenges => "verify_rejects_extra_air_challenges",
            Self::AirOpeningIndex => "verify_rejects_air_opening_index_mismatch",
            Self::AirOpeningCount => "verify_rejects_air_opening_count_mismatch",
            Self::FinalFriMerklePath => "verify_rejects_wrong_final_fri_merkle_path",
            Self::ZeroLdeDomain => "verify_rejects_zero_lde_domain_size",
            Self::NonzeroLdeDomain => "verify_rejects_nonzero_lde_domain_size_tamper",
            Self::FriFoldedValue => "verify_rejects_wrong_fri_folded_value",
            Self::FinalFriValue => "verify_rejects_wrong_final_fri_value",
        }
    }

    fn apply(self, proof: &mut Proof) {
        match self {
            Self::FriLayerLength => {
                assert!(
                    proof.fri_layers.len() > 1,
                    "expected at least one FRI layer plus terminal root"
                );
                proof.fri_layers.pop();
            }
            Self::FriLayerMutation => proof.fri_layers[0][0] ^= 0x01,
            Self::FriChallengeLength => {
                assert!(!proof.betas.is_empty(), "expected at least one FRI beta");
                proof.betas.pop();
            }
            Self::QueryCount => {
                assert!(!proof.queries.is_empty(), "expected queries in proof");
                proof.queries.pop();
            }
            Self::QueryPermutation => proof.queries.swap(0, 1),
            Self::AirPermutation => proof.air_openings.swap(0, 1),
            Self::FriQueryPermutation => proof.fri_queries.swap(0, 1),
            Self::DuplicateQuery => proof.queries[1] = proof.queries[0].clone(),
            Self::QueryValue => {
                let query = &mut proof.queries[0];
                query.value = query.value.wrapping_add(1);
            }
            Self::QueryChunkValue => {
                let value = &mut proof.queries[0].chunk_values[0];
                *value = value.wrapping_add(1);
            }
            Self::QueryMerklePath => {
                let sibling = &mut proof.queries[0].merkle_path[0];
                *sibling = sibling.wrapping_add(1);
            }
            Self::AirCompositionRoot => proof.air_composition_root[0] ^= 0x01,
            Self::AirTraceRoot => proof.air_trace_root[0] ^= 0x01,
            Self::MissingAirChallenges => proof.alphas.clear(),
            Self::ExtraAirChallenges => proof.alphas.push(42),
            Self::AirOpeningIndex => {
                let opening = &mut proof.air_openings[0];
                opening.index = opening.index.wrapping_add(1);
            }
            Self::AirOpeningCount => {
                assert!(
                    !proof.air_openings.is_empty(),
                    "expected sampled AIR openings"
                );
                proof.air_openings.pop();
            }
            Self::FinalFriMerklePath => {
                let sibling = &mut proof.fri_queries[0].final_merkle_path[0];
                *sibling = sibling.wrapping_add(1);
            }
            Self::ZeroLdeDomain => proof.lde_domain_size = 0,
            Self::NonzeroLdeDomain => {
                proof.lde_domain_size = proof.lde_domain_size.saturating_add(1);
            }
            Self::FriFoldedValue => {
                let round = &mut proof.fri_queries[0].rounds[0];
                round.folded_value = round.folded_value.wrapping_add(1);
            }
            Self::FinalFriValue => {
                let value = &mut proof.fri_queries[0].final_values[0];
                *value = value.wrapping_add(1);
            }
        }
    }

    fn matches_error(self, err: &Error, proof: &Proof) -> bool {
        match (self, err) {
            (
                Self::FriLayerLength,
                Error::FriLayerLengthMismatch { .. } | Error::FriChallengeLengthMismatch { .. },
            )
            | (
                Self::FriLayerMutation,
                Error::FriLayerMismatch { round: 0 } | Error::FriChallengeMismatch { round: 0 },
            )
            | (Self::FriChallengeLength, Error::FriChallengeLengthMismatch { .. })
            | (Self::QueryCount, Error::QueryCountMismatch { .. })
            | (
                Self::QueryPermutation | Self::FriQueryPermutation,
                Error::QueryMismatch { index: 0 },
            )
            | (Self::AirPermutation, Error::AirOpeningMismatch { index: 0 })
            | (Self::DuplicateQuery, Error::QueryMismatch { index: 1 })
            | (Self::QueryValue | Self::FriFoldedValue, Error::QueryMismatch { .. })
            | (
                Self::QueryChunkValue | Self::FinalFriValue,
                Error::QueryMismatch { .. } | Error::QueryMerklePathMismatch { .. },
            )
            | (
                Self::QueryMerklePath | Self::FinalFriMerklePath,
                Error::QueryMerklePathMismatch { .. },
            )
            | (
                Self::MissingAirChallenges,
                Error::AirChallengeCountMismatch {
                    expected: 2,
                    actual: 0,
                },
            )
            | (Self::AirOpeningIndex, Error::AirOpeningMismatch { index: 0 })
            | (Self::ZeroLdeDomain, Error::QueryIndexOutOfRange { index: 0, len: 0 })
            | (Self::NonzeroLdeDomain, Error::LookupRootMismatch | Error::QueryMismatch { .. }) => {
                true
            }
            (Self::ExtraAirChallenges, Error::AirChallengeCountMismatch { expected, actual }) => {
                *expected == AIR_COMPOSITION_ALPHA_COUNT
                    && *actual == AIR_COMPOSITION_ALPHA_COUNT + 1
            }
            (Self::AirOpeningCount, Error::AirOpeningCountMismatch { expected, actual }) => {
                *expected == proof.queries.len() && *actual + 1 == *expected
            }
            (Self::AirCompositionRoot | Self::AirTraceRoot, _) => true,
            _ => false,
        }
    }
}

#[test]
fn verify_rejects_direct_proof_mutations_matrix() {
    for case in DirectProofRejection::ALL {
        let _case_name = case.name();
        let (batch, mut proof) = direct_proof_with_size(32);
        case.apply(&mut proof);
        let err = verify(&batch, &proof).unwrap_err();
        let rejected_as_expected = case.matches_error(&err, &proof);

        if matches!(case, DirectProofRejection::NonzeroLdeDomain) {
            assert!(rejected_as_expected, "unexpected verifier error: {err:?}");
        } else {
            assert!(rejected_as_expected);
        }
    }
}

#[test]
fn verify_rejects_extra_fri_layer_for_domain_schedule() {
    let (batch, mut proof) = sample_proof_with_size(32);
    let terminal = *proof
        .fri_layers
        .last()
        .expect("expected terminal FRI layer");
    proof.fri_layers.push(terminal);

    let err = verify(&batch, &proof).unwrap_err();

    assert!(matches!(
        err,
        Error::FriLayerLengthMismatch { expected, actual }
            if actual == expected + 1
    ));
}

#[test]
fn verify_rejects_empty_and_malformed_fri_layer_roots() {
    let (batch, proof) = sample_proof_with_size(32);
    assert_verify_rejects(
        &batch,
        &proof,
        |tampered| tampered.fri_layers.clear(),
        |err| {
            matches!(
                err,
                Error::FriLayerLengthMismatch {
                    expected: _,
                    actual: 0
                }
            )
        },
    );
    assert_verify_rejects(
        &batch,
        &proof,
        |tampered| {
            let root = tampered
                .fri_layers
                .last_mut()
                .expect("expected terminal FRI root");
            root[8] = 1;
        },
        |err| matches!(err, Error::FriLayerMismatch { .. }),
    );
}

#[test]
fn verify_rejects_fri_and_air_vector_count_mismatches() {
    let (batch, proof) = sample_proof_with_size(32);
    assert_verify_rejects(
        &batch,
        &proof,
        |tampered| {
            tampered.fri_queries.pop();
        },
        |err| {
            matches!(
                err,
                Error::QueryCountMismatch {
                    expected,
                    actual
                } if *expected == proof.queries.len() && *actual + 1 == *expected
            )
        },
    );
    assert_verify_rejects(
        &batch,
        &proof,
        |tampered| {
            let extra = tampered
                .fri_queries
                .first()
                .expect("expected sampled FRI query")
                .clone();
            tampered.fri_queries.push(extra);
        },
        |err| {
            matches!(
                err,
                Error::QueryCountMismatch {
                    expected,
                    actual
                } if *expected == proof.queries.len() && *actual == *expected + 1
            )
        },
    );
    assert_verify_rejects(
        &batch,
        &proof,
        |tampered| {
            let extra = tampered
                .air_openings
                .first()
                .expect("expected sampled AIR opening")
                .clone();
            tampered.air_openings.push(extra);
        },
        |err| {
            matches!(
                err,
                Error::AirOpeningCountMismatch {
                    expected,
                    actual
                } if *expected == proof.queries.len() && *actual == *expected + 1
            )
        },
    );
}

#[test]
fn verify_rejects_malformed_query_and_air_openings() {
    let (batch, proof) = sample_proof_with_size(32);
    assert_verify_rejects(
        &batch,
        &proof,
        |tampered| {
            let query = tampered
                .queries
                .first_mut()
                .expect("expected sampled query");
            query.index = query.index.wrapping_add(1);
        },
        |err| matches!(err, Error::QueryMismatch { index: 0 }),
    );
    assert_verify_rejects(
        &batch,
        &proof,
        |tampered| {
            tampered
                .queries
                .first_mut()
                .expect("expected sampled query")
                .chunk_values
                .clear();
        },
        |err| matches!(err, Error::QueryMismatch { index: 0 }),
    );
    assert_verify_rejects(
        &batch,
        &proof,
        |tampered| {
            tampered
                .queries
                .first_mut()
                .expect("expected sampled query")
                .chunk_values
                .push(0);
        },
        |err| matches!(err, Error::QueryMismatch { index: 0 }),
    );
    assert_verify_rejects(
        &batch,
        &proof,
        |tampered| {
            tampered
                .air_openings
                .first_mut()
                .expect("expected sampled AIR opening")
                .current_row
                .pop();
        },
        |err| matches!(err, Error::AirOpeningMismatch { index: 0 }),
    );
    assert_verify_rejects(
        &batch,
        &proof,
        |tampered| {
            tampered
                .air_openings
                .first_mut()
                .expect("expected sampled AIR opening")
                .next_row
                .pop();
        },
        |err| matches!(err, Error::AirOpeningMismatch { index: 0 }),
    );
    assert_verify_rejects(
        &batch,
        &proof,
        |tampered| {
            tampered
                .air_openings
                .first_mut()
                .expect("expected sampled AIR opening")
                .current_row_path
                .push(0);
        },
        |err| matches!(err, Error::AirMerklePathMismatch { index: 0 }),
    );
}

#[test]
fn verify_rejects_wrong_air_challenge_values() {
    let (batch, proof) = sample_proof_with_size(32);
    assert_verify_rejects(
        &batch,
        &proof,
        |tampered| {
            let alpha = tampered.alphas.first_mut().expect("expected AIR challenge");
            *alpha = alpha.wrapping_add(1);
        },
        |err| matches!(err, Error::FriChallengeMismatch { round: 0 }),
    );
}

#[derive(Clone, Copy)]
enum LimitRejection {
    TransitionCount,
    BatchSize,
    FriLayerCount,
    AirRows,
    QueryCount,
    ExtraFriQuery,
    ExtraAirOpening,
    QueryChunks,
    QueryMerklePath,
    ProofPayload,
    AirMerklePaths,
    FinalFriValues,
    FriRoundValues,
    FinalFriMerklePath,
    FriRoundMerklePath,
}

struct LimitRejectionFixture {
    batch: TransitionBatch,
    proof: Proof,
    limit: VerifyLimit,
    actual: usize,
    max: usize,
}

impl LimitRejection {
    const ALL: [Self; 15] = [
        Self::TransitionCount,
        Self::BatchSize,
        Self::FriLayerCount,
        Self::AirRows,
        Self::QueryCount,
        Self::ExtraFriQuery,
        Self::ExtraAirOpening,
        Self::QueryChunks,
        Self::QueryMerklePath,
        Self::ProofPayload,
        Self::AirMerklePaths,
        Self::FinalFriValues,
        Self::FriRoundValues,
        Self::FinalFriMerklePath,
        Self::FriRoundMerklePath,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::TransitionCount => "verify_limits_reject_transition_count_limit",
            Self::BatchSize => "verify_limits_reject_batch_size_limit",
            Self::FriLayerCount => "verify_limits_reject_fri_layer_count_limit",
            Self::AirRows => "verify_limits_reject_oversized_air_rows",
            Self::QueryCount => "verify_limits_reject_query_count_limit",
            Self::ExtraFriQuery => "verify_limits_reject_extra_fri_query_count",
            Self::ExtraAirOpening => "verify_limits_reject_extra_air_opening_count",
            Self::QueryChunks => "verify_limits_reject_oversized_query_chunks",
            Self::QueryMerklePath => "verify_limits_reject_oversized_query_merkle_path",
            Self::ProofPayload => "verify_limits_reject_oversized_proof_payload",
            Self::AirMerklePaths => "verify_limits_reject_oversized_air_merkle_paths",
            Self::FinalFriValues => "verify_limits_reject_oversized_final_fri_values",
            Self::FriRoundValues => "verify_limits_reject_oversized_fri_round_values",
            Self::FinalFriMerklePath => "verify_limits_reject_oversized_final_fri_merkle_path",
            Self::FriRoundMerklePath => "verify_limits_reject_oversized_fri_round_merkle_path",
        }
    }

    #[allow(clippy::too_many_lines)]
    fn fixture(self) -> LimitRejectionFixture {
        let prover = Prover::canonical("fastpq-lane-balanced").unwrap();
        let (batch, mut proof) = match self {
            Self::TransitionCount => {
                let proof_batch = sample_batch();
                let proof = prover.prove(&proof_batch).unwrap();
                (sample_batch_with_size(3), proof)
            }
            Self::BatchSize => {
                let batch = sample_batch();
                let proof = prover.prove(&batch).unwrap();
                (batch, proof)
            }
            _ => {
                let batch = sample_batch_with_size(32);
                let proof = prover.prove(&batch).unwrap();
                (batch, proof)
            }
        };

        let (limit, actual, max) = match self {
            Self::TransitionCount => {
                let actual = batch.transitions.len();
                (VerifyLimit::Transitions, actual, actual - 1)
            }
            Self::BatchSize => {
                let actual = batch_size_hint(&batch);
                assert!(actual > 0, "sample batch must have a byte footprint");
                (VerifyLimit::BatchBytes, actual, actual - 1)
            }
            Self::FriLayerCount => {
                let actual = proof.fri_layers.len();
                assert!(actual > 0, "proof must carry FRI layer roots");
                (VerifyLimit::FriLayers, actual, actual - 1)
            }
            Self::AirRows => {
                let opening = proof
                    .air_openings
                    .first()
                    .expect("expected sampled AIR opening");
                let actual = opening.current_row.len();
                assert!(actual > 0, "AIR row must carry trace values");
                (VerifyLimit::AirRowValues, actual, actual - 1)
            }
            Self::QueryCount => {
                let actual = proof.queries.len();
                assert!(actual > 0, "proof must carry sampled queries");
                (VerifyLimit::Queries, actual, actual - 1)
            }
            Self::ExtraFriQuery => {
                let max = proof.queries.len();
                assert!(max > 0, "proof must carry sampled queries");
                let extra = proof
                    .fri_queries
                    .first()
                    .expect("expected sampled FRI query")
                    .clone();
                proof.fri_queries.push(extra);
                (VerifyLimit::Queries, max + 1, max)
            }
            Self::ExtraAirOpening => {
                let max = proof.queries.len();
                assert!(max > 0, "proof must carry sampled queries");
                let extra = proof
                    .air_openings
                    .first()
                    .expect("expected sampled AIR opening")
                    .clone();
                proof.air_openings.push(extra);
                (VerifyLimit::Queries, max + 1, max)
            }
            Self::QueryChunks => {
                let query = proof.queries.first().expect("expected sampled query");
                let actual = query.chunk_values.len();
                assert!(actual > 0, "query chunk must carry values");
                (VerifyLimit::QueryChunkValues, actual, actual - 1)
            }
            Self::QueryMerklePath => {
                let query = proof.queries.first_mut().expect("expected sampled query");
                query
                    .merkle_path
                    .resize(DEFAULT_MAX_VERIFY_QUERY_PATH_LEN + 1, 0);
                (
                    VerifyLimit::QueryPathLen,
                    DEFAULT_MAX_VERIFY_QUERY_PATH_LEN + 1,
                    DEFAULT_MAX_VERIFY_QUERY_PATH_LEN,
                )
            }
            Self::ProofPayload => {
                let actual = proof_size_hint(&proof);
                assert!(actual > 0, "proof size hint should be non-zero");
                (VerifyLimit::ProofBytes, actual, actual - 1)
            }
            Self::AirMerklePaths => {
                let opening = proof
                    .air_openings
                    .first()
                    .expect("expected sampled AIR opening");
                let actual = opening.current_row_path.len();
                assert!(actual > 0, "AIR opening must carry Merkle siblings");
                (VerifyLimit::QueryPathLen, actual, actual - 1)
            }
            Self::FinalFriValues => {
                let query = proof
                    .fri_queries
                    .first_mut()
                    .expect("expected FRI query opening");
                query
                    .final_values
                    .resize(DEFAULT_MAX_VERIFY_FRI_ROUND_VALUES + 1, 0);
                (
                    VerifyLimit::FriRoundValues,
                    DEFAULT_MAX_VERIFY_FRI_ROUND_VALUES + 1,
                    DEFAULT_MAX_VERIFY_FRI_ROUND_VALUES,
                )
            }
            Self::FriRoundValues => {
                let round = proof
                    .fri_queries
                    .first()
                    .and_then(|query| query.rounds.first())
                    .expect("expected FRI round opening");
                let actual = round.values.len();
                assert!(actual > 0, "FRI round must carry opened values");
                (VerifyLimit::FriRoundValues, actual, actual - 1)
            }
            Self::FinalFriMerklePath => {
                let query = proof
                    .fri_queries
                    .first_mut()
                    .expect("expected FRI query opening");
                query
                    .final_merkle_path
                    .resize(DEFAULT_MAX_VERIFY_QUERY_PATH_LEN + 1, 0);
                (
                    VerifyLimit::QueryPathLen,
                    DEFAULT_MAX_VERIFY_QUERY_PATH_LEN + 1,
                    DEFAULT_MAX_VERIFY_QUERY_PATH_LEN,
                )
            }
            Self::FriRoundMerklePath => {
                let round = proof
                    .fri_queries
                    .first_mut()
                    .and_then(|query| query.rounds.first_mut())
                    .expect("expected FRI round opening");
                round
                    .merkle_path
                    .resize(DEFAULT_MAX_VERIFY_QUERY_PATH_LEN + 1, 0);
                (
                    VerifyLimit::QueryPathLen,
                    DEFAULT_MAX_VERIFY_QUERY_PATH_LEN + 1,
                    DEFAULT_MAX_VERIFY_QUERY_PATH_LEN,
                )
            }
        };

        LimitRejectionFixture {
            batch,
            proof,
            limit,
            actual,
            max,
        }
    }
}

#[test]
fn verify_limit_rejections_matrix() {
    for case in LimitRejection::ALL {
        let _case_name = case.name();
        let fixture = case.fixture();
        let err = verify_with_limits(
            &fixture.batch,
            &fixture.proof,
            fixture.limit.limits(fixture.max),
        )
        .unwrap_err();

        assert!(matches!(
            err,
            Error::VerifierLimitExceeded { limit, actual, max }
                if limit == fixture.limit.name()
                    && actual == fixture.actual
                    && max == fixture.max
        ));
    }
}

#[test]
fn enforce_verify_limits_allows_values_at_exact_boundaries() {
    let batch = TransitionBatch::new("fastpq-lane-balanced", PublicInputs::default());
    let proof = materialise_sample_artifact(sample_backend_artifact()).unwrap();
    let limits = VerifyLimits {
        max_transitions: batch.transitions.len(),
        max_batch_bytes: batch_size_hint(&batch),
        max_proof_bytes: proof_size_hint(&proof),
        max_fri_layers: proof.fri_layers.len(),
        max_queries: proof.queries.len(),
        max_query_chunk_values: proof.queries[0].chunk_values.len(),
        max_query_path_len: 0,
        max_fri_round_values: proof.fri_queries[0].final_values.len(),
        max_air_row_values: 0,
    };

    enforce_verify_limits(&batch, &proof, limits).unwrap();
}

#[test]
fn enforce_verify_limits_rejects_air_next_and_composition_paths() {
    let batch = TransitionBatch::new("fastpq-lane-balanced", PublicInputs::default());
    let mut proof = materialise_sample_artifact(sample_backend_artifact()).unwrap();
    proof.air_openings[0].next_row_path.push(7);
    let limits = VerifyLimit::QueryPathLen.limits(0);
    let err = enforce_verify_limits(&batch, &proof, limits).unwrap_err();
    assert!(matches!(
        err,
        Error::VerifierLimitExceeded {
            limit: "max_query_path_len",
            actual: 1,
            max: 0
        }
    ));

    let mut proof = materialise_sample_artifact(sample_backend_artifact()).unwrap();
    proof.air_openings[0].composition_path.push(8);
    let err = enforce_verify_limits(&batch, &proof, limits).unwrap_err();
    assert!(matches!(
        err,
        Error::VerifierLimitExceeded {
            limit: "max_query_path_len",
            actual: 1,
            max: 0
        }
    ));
}

#[test]
fn verify_rejects_malformed_fri_query_chain() {
    let (batch, proof) = sample_proof_with_size(32);
    assert_verify_rejects(
        &batch,
        &proof,
        |tampered| {
            let round = tampered
                .fri_queries
                .first_mut()
                .and_then(|query| query.rounds.first_mut())
                .expect("expected sampled FRI round");
            round.values.pop();
        },
        |err| matches!(err, Error::QueryMismatch { .. }),
    );
    assert_verify_rejects(
        &batch,
        &proof,
        |tampered| {
            let query = tampered
                .fri_queries
                .first_mut()
                .expect("expected FRI query opening");
            query.initial_index = query.initial_index.wrapping_add(1);
        },
        |err| matches!(err, Error::QueryMismatch { index: 0 }),
    );
    assert_verify_rejects(
        &batch,
        &proof,
        |tampered| {
            let round = tampered
                .fri_queries
                .first_mut()
                .and_then(|query| query.rounds.first_mut())
                .expect("expected FRI round opening");
            round.round = round.round.wrapping_add(1);
        },
        |err| matches!(err, Error::QueryMismatch { index: 0 }),
    );
    assert_verify_rejects(
        &batch,
        &proof,
        |tampered| {
            let round = tampered
                .fri_queries
                .first_mut()
                .and_then(|query| query.rounds.first_mut())
                .expect("expected FRI round opening");
            round.index = round.index.wrapping_add(1);
        },
        |err| matches!(err, Error::QueryMismatch { index: 0 }),
    );
}

#[test]
fn verify_rejects_malformed_fri_query_chain_lengths() {
    let (batch, proof) = sample_proof_with_size(32);
    assert_verify_rejects(
        &batch,
        &proof,
        |tampered| {
            tampered
                .fri_queries
                .first_mut()
                .and_then(|query| query.rounds.first_mut())
                .expect("expected FRI round opening")
                .values
                .clear();
        },
        |err| matches!(err, Error::QueryMismatch { index: 0 }),
    );
    assert_verify_rejects(
        &batch,
        &proof,
        |tampered| {
            tampered
                .fri_queries
                .first_mut()
                .expect("expected FRI query opening")
                .rounds
                .pop();
        },
        |err| matches!(err, Error::FriChallengeLengthMismatch { .. }),
    );
    assert_verify_rejects(
        &batch,
        &proof,
        |tampered| {
            let query = tampered
                .fri_queries
                .first_mut()
                .expect("expected FRI query opening");
            query.final_index = query.final_index.wrapping_add(1);
        },
        |err| matches!(err, Error::QueryMismatch { index: 0 }),
    );
    assert_verify_rejects(
        &batch,
        &proof,
        |tampered| {
            tampered
                .fri_queries
                .first_mut()
                .expect("expected FRI query opening")
                .final_values
                .clear();
        },
        |err| matches!(err, Error::QueryMismatch { index: 0 }),
    );
    assert_verify_rejects(
        &batch,
        &proof,
        |tampered| {
            tampered
                .fri_queries
                .first_mut()
                .expect("expected FRI query opening")
                .final_values
                .push(0);
        },
        |err| matches!(err, Error::QueryMismatch { index: 0 }),
    );
}

#[test]
fn verify_fri_query_chain_rejects_zero_arity() {
    let fri_query = FriQueryOpening {
        initial_index: 0,
        rounds: Vec::new(),
        final_index: 0,
        final_values: vec![1],
        final_merkle_path: Vec::new(),
    };
    let err = verify_fri_query_chain_for_test(0, 1, &fri_query, &[], &[], &[], 0).unwrap_err();
    assert!(matches!(err, Error::FriArity(0)));
}

#[test]
fn verify_fri_query_chain_accepts_terminal_leaf_without_rounds() {
    let final_values = vec![42];
    let (final_root, final_path) = single_fri_leaf_root_and_path(0, 0, &final_values);
    let fri_layers = vec![final_root];
    let fri_query = FriQueryOpening {
        initial_index: 0,
        rounds: Vec::new(),
        final_index: 0,
        final_values,
        final_merkle_path: final_path,
    };

    verify_fri_query_chain_for_test(0, 42, &fri_query, &fri_layers, &[], &[1], 2).unwrap();
}

#[test]
fn verify_fri_query_chain_accepts_single_fold_round() {
    let beta = 3;
    let round_values = vec![10, 20];
    let folded = fold_fri_values(&round_values, beta);
    let final_values = vec![folded];
    let (round_root, round_path) = single_fri_leaf_root_and_path(0, 0, &round_values);
    let (final_root, final_path) = single_fri_leaf_root_and_path(1, 0, &final_values);
    let fri_layers = vec![round_root, final_root];
    let fri_query = FriQueryOpening {
        initial_index: 1,
        rounds: vec![FriRoundOpening {
            round: 0,
            index: 1,
            values: round_values,
            folded_value: folded,
            merkle_path: round_path,
        }],
        final_index: 0,
        final_values,
        final_merkle_path: final_path,
    };

    verify_fri_query_chain_for_test(1, 20, &fri_query, &fri_layers, &[beta], &[2, 1], 2).unwrap();
}

#[test]
fn verify_fri_query_chain_accepts_nonzero_final_offset() {
    let beta = 5;
    let round_values = vec![12, 34];
    let sibling_values = vec![77, 88];
    let sibling_folded = fold_fri_values(&sibling_values, beta);
    let folded = fold_fri_values(&round_values, beta);
    let final_values = vec![sibling_folded, folded];
    let (round_root, round_path) = two_fri_leaf_root_and_path(0, 1, &round_values, &sibling_values);
    let (final_root, final_path) = single_fri_leaf_root_and_path(1, 0, &final_values);
    let fri_layers = vec![round_root, final_root];
    let fri_query = FriQueryOpening {
        initial_index: 3,
        rounds: vec![FriRoundOpening {
            round: 0,
            index: 3,
            values: round_values,
            folded_value: folded,
            merkle_path: round_path,
        }],
        final_index: 1,
        final_values,
        final_merkle_path: final_path,
    };

    verify_fri_query_chain_for_test(3, 34, &fri_query, &fri_layers, &[beta], &[4, 2], 2).unwrap();
}

#[test]
fn verify_fri_query_chain_rejects_single_fold_round_mismatch() {
    let beta = 3;
    let round_values = vec![10, 20];
    let folded = fold_fri_values(&round_values, beta);
    let final_values = vec![folded];
    let (round_root, round_path) = single_fri_leaf_root_and_path(0, 0, &round_values);
    let (final_root, final_path) = single_fri_leaf_root_and_path(1, 0, &final_values);
    let mut fri_layers = vec![round_root, final_root];
    let fri_query = FriQueryOpening {
        initial_index: 1,
        rounds: vec![FriRoundOpening {
            round: 0,
            index: 1,
            values: round_values,
            folded_value: folded,
            merkle_path: round_path,
        }],
        final_index: 0,
        final_values,
        final_merkle_path: final_path,
    };

    fri_layers[0][0] ^= 0x01;
    let err = verify_fri_query_chain_for_test(1, 20, &fri_query, &fri_layers, &[beta], &[2, 1], 2)
        .unwrap_err();
    assert!(matches!(err, Error::QueryMerklePathMismatch { index: 0 }));

    let mut bad_query = fri_query;
    bad_query.rounds[0].folded_value = bad_query.rounds[0].folded_value.wrapping_add(1);
    fri_layers[0][0] ^= 0x01;
    let err = verify_fri_query_chain_for_test(1, 20, &bad_query, &fri_layers, &[beta], &[2, 1], 2)
        .unwrap_err();
    assert!(matches!(err, Error::QueryMismatch { index: 0 }));
}

#[test]
fn verify_fri_query_chain_rejects_offset_value_mismatches() {
    let beta = 5;
    let round_values = vec![12, 34];
    let sibling_values = vec![77, 88];
    let sibling_folded = fold_fri_values(&sibling_values, beta);
    let folded = fold_fri_values(&round_values, beta);
    let final_values = vec![sibling_folded, folded];
    let (round_root, round_path) = two_fri_leaf_root_and_path(0, 1, &round_values, &sibling_values);
    let (final_root, final_path) = single_fri_leaf_root_and_path(1, 0, &final_values);
    let fri_layers = vec![round_root, final_root];
    let fri_query = FriQueryOpening {
        initial_index: 3,
        rounds: vec![FriRoundOpening {
            round: 0,
            index: 3,
            values: round_values,
            folded_value: folded,
            merkle_path: round_path,
        }],
        final_index: 1,
        final_values,
        final_merkle_path: final_path,
    };

    let err = verify_fri_query_chain_for_test(3, 35, &fri_query, &fri_layers, &[beta], &[4, 2], 2)
        .unwrap_err();
    assert!(matches!(err, Error::QueryMismatch { index: 0 }));

    let mut bad_final_query = fri_query;
    bad_final_query.final_values[1] = bad_final_query.final_values[1].wrapping_add(1);
    let err =
        verify_fri_query_chain_for_test(3, 34, &bad_final_query, &fri_layers, &[beta], &[4, 2], 2)
            .unwrap_err();
    assert!(matches!(err, Error::QueryMismatch { index: 0 }));
}
