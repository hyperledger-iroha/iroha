//! Generates chunk metadata and a canonical Norito manifest for a given payload.
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use blake3::Hash;
use ed25519_dalek::{Signer as _, SigningKey};
use iroha_crypto::{Algorithm, HybridPublicKey, HybridSuite, PublicKey};
use norito::{
    json::{Map, Value, to_string_pretty},
    to_bytes,
};
use rand::rng;
use sorafs_car::{
    CarBuildPlan, CarChunk, CarStreamingWriter, CarWriteStats, ChunkStore, DirectoryPayload,
    FilePayload, FilePlan, InMemoryPayload, PorMerkleTree, compute_chunk_plan_digest_sha3,
    fetch_plan::{
        MANIFEST_BUILDER_REPORT_SCHEMA_V1, chunk_fetch_plan_from_json, chunk_fetch_plan_to_string,
        try_chunk_fetch_specs_to_json,
    },
    gateway::{MAX_COUNCIL_ENVELOPE_BYTES, verify_council_submission},
    por_json::{parse_proof_spec, proof_from_value, proof_to_value, sample_to_map, tree_to_value},
};
#[path = "common/output_fs.rs"]
mod output_fs;
#[cfg(not(windows))]
#[path = "common/output_path.rs"]
mod output_path;
use output_fs::open_output_file;
#[cfg(windows)]
#[path = "sorafs_manifest_builder/council_key_windows.rs"]
mod council_key_windows;
#[cfg(windows)]
use council_key_windows::read as read_council_signing_key_file;
use sorafs_manifest::{
    AliasClaim, ChunkingProfileV1, CouncilSignature, DagCodecId, GovernanceProofs, ManifestBuilder,
    ManifestV1, PinPolicy, PinPolicyConstraints, ProfileId, StorageClass, chunker_registry,
    hybrid_envelope::{HybridPayloadEnvelopeV1, encrypt_payload},
    validate_manifest,
};
use std::{
    env,
    fs::{self, File, read},
    io::{self, BufReader, BufWriter, Cursor, Read, Write},
    path::{Path, PathBuf},
    process,
};
const COUNCIL_SIGNING_KEY_SEED_BYTES: usize = 32;
struct CouncilSigningSeed([u8; COUNCIL_SIGNING_KEY_SEED_BYTES]);
impl CouncilSigningSeed {
    fn as_bytes(&self) -> &[u8; COUNCIL_SIGNING_KEY_SEED_BYTES] {
        &self.0
    }
}
impl Drop for CouncilSigningSeed {
    fn drop(&mut self) {
        iroha_crypto::zeroize_value_for_confidential_discard(&mut self.0);
    }
}
fn main() {
    if let Err(err) = run() {
        eprintln!("error: {err}");
        process::exit(1);
    }
}
#[derive(Clone)]
enum JsonSource {
    File(PathBuf),
    Stdin,
}
#[path = "sorafs_manifest_builder/capacity.rs"]
mod capacity;
#[path = "sorafs_manifest_builder/provider_admission.rs"]
mod provider_admission;
/// The part of an argument that an error may show: the name of an option, without its value.
///
/// Signing keys are accepted only as files, so a word that is not an option may be key material
/// typed as its own argument and is never shown.
fn shown_argument(argument: &str) -> &str {
    if argument.starts_with('-') {
        argument.split_once('=').map_or(argument, |(name, _)| name)
    } else {
        "<argument>"
    }
}
/// Split one `--key=value` option. A word that is not an option is refused before it is split,
/// so it never reaches an error text as an option name.
fn split_option(argument: &str) -> Result<(&str, &str), String> {
    argument
        .split_once('=')
        .filter(|_| argument.starts_with('-'))
        .ok_or_else(|| {
            format!(
                "expected key=value option, got: {}",
                shown_argument(argument)
            )
        })
}
fn run() -> Result<(), String> {
    let mut args = env::args().skip(1);
    let first_arg = args.next().ok_or_else(|| usage().to_string())?;
    if first_arg == "capacity" {
        let remaining: Vec<String> = args.collect();
        return capacity::run(remaining.into_iter());
    }
    if first_arg == "provider-admission" {
        let remaining: Vec<String> = args.collect();
        return provider_admission::run(remaining.into_iter());
    }
    if first_arg == "--list-chunker-profiles" {
        return list_chunker_profiles(args);
    }
    let input_arg = first_arg;
    let mut opts = Options::default();
    for arg in args {
        let (key, value) = split_option(&arg)?;
        match key {
            "--plan" => {
                opts.plan_in = Some(if value == "-" {
                    JsonSource::Stdin
                } else {
                    JsonSource::File(PathBuf::from(value))
                });
            }
            "--root-cid" => opts.root_cid = Some(parse_hex_vec(value)?),
            "--dag-codec" => opts.dag_codec = Some(parse_u64(value)?),
            "--car-digest" => opts.car_digest = Some(parse_hex_array(value)?),
            "--car-size" => opts.car_size = Some(parse_u64(value)?),
            "--car-cid" => opts.car_cid = Some(parse_hex_vec(value)?),
            "--chunker-profile-id" => {
                let id = parse_u32(value)?;
                if let Some(existing) = opts.chunker_profile_id
                    && existing != id
                {
                    return Err("chunker profile specified multiple times".to_string());
                }
                opts.chunker_profile_id = Some(id);
            }
            "--chunker-profile" => {
                let handle = parse_profile_handle(value, "--chunker-profile")?;
                let descriptor = chunker_registry::lookup_by_handle(&handle).ok_or_else(|| {
                    format!(
                        "unknown chunker profile handle: {handle}. expected namespace.name@semver"
                    )
                })?;
                let id = descriptor.id.0;
                if let Some(existing) = opts.chunker_profile_id
                    && existing != id
                {
                    return Err(
                            "chunker profile specified via both --chunker-profile-id and --chunker-profile"
                                .to_string(),
                    );
                }
                opts.chunker_profile_id = Some(id);
            }
            "--min-replicas" => opts.min_replicas = Some(parse_u16(value)?),
            "--storage-class" => opts.storage_class = Some(parse_storage_class(value)?),
            "--retention-epoch" => {
                let retention_epoch = parse_u64(value)?;
                if retention_epoch == 0 {
                    return Err("--retention-epoch must be greater than zero".to_owned());
                }
                if opts.retention_epoch.replace(retention_epoch).is_some() {
                    return Err("--retention-epoch may only be specified once".to_owned());
                }
            }
            "--alias" => opts.alias_claims.push(parse_alias_hex(value)?),
            "--alias-file" => opts.alias_claims.push(parse_alias_file(value)?),
            "--metadata" => opts.metadata.push(parse_metadata(value)?),
            "--council-signature" => push_council_signature(&mut opts, value)?,
            "--council-signature-file" => push_council_signature_file(&mut opts, value)?,
            "--council-signature-public-key" => {
                opts.council_signature_public = Some(parse_hex_vec(value)?)
            }
            "--council-signature-public-key-file" => {
                opts.council_signature_public = Some(read_file_bytes(value)?)
            }
            "--council-signing-key-file" => {
                if opts.council_signing_seed.is_some() {
                    return Err("--council-signing-key-file may only be specified once".into());
                }
                opts.council_signing_seed = Some(read_council_signing_key_file(Path::new(value))?);
            }
            "--hybrid-recipient-x25519" => {
                set_unique_vec(
                    &mut opts.hybrid_public_x25519,
                    parse_hex_vec(value)?,
                    "--hybrid-recipient-x25519",
                )?;
            }
            "--hybrid-recipient-x25519-file" => {
                set_unique_vec(
                    &mut opts.hybrid_public_x25519,
                    read_file_bytes(value)?,
                    "--hybrid-recipient-x25519-file",
                )?;
            }
            "--hybrid-recipient-kyber" => {
                set_unique_vec(
                    &mut opts.hybrid_public_kyber,
                    parse_hex_vec(value)?,
                    "--hybrid-recipient-kyber",
                )?;
            }
            "--hybrid-recipient-kyber-file" => {
                set_unique_vec(
                    &mut opts.hybrid_public_kyber,
                    read_file_bytes(value)?,
                    "--hybrid-recipient-kyber-file",
                )?;
            }
            "--manifest-out" => opts.manifest_out = Some(PathBuf::from(value)),
            "--manifest-signatures-out" => {
                opts.manifest_signatures_out = Some(PathBuf::from(value))
            }
            "--manifest-signatures-in" => opts.manifest_signatures_in = Some(PathBuf::from(value)),
            "--car-out" => opts.car_out = Some(PathBuf::from(value)),
            "--json-out" => opts.json_out = Some(PathBuf::from(value)),
            "--hybrid-envelope-out" => {
                opts.hybrid_envelope_out = Some(PathBuf::from(value));
            }
            "--hybrid-envelope-json-out" => {
                opts.hybrid_envelope_json_out = Some(PathBuf::from(value));
            }
            "--por-json-out" => opts.por_json_out = Some(PathBuf::from(value)),
            "--chunk-fetch-plan-out" => opts.chunk_fetch_plan_out = Some(PathBuf::from(value)),
            "--por-proof" => opts.por_proof = Some(parse_proof_spec(value)?),
            "--por-proof-out" => opts.por_proof_out = Some(PathBuf::from(value)),
            "--por-proof-verify" => opts.por_proof_verify = Some(PathBuf::from(value)),
            "--por-sample" => {
                let count = parse_nonzero_usize_decimal(value, "--por-sample")?;
                opts.por_sample_count = Some(count);
            }
            "--por-sample-seed" => {
                let seed = parse_u64(value)?;
                opts.por_sample_seed = Some(seed);
            }
            "--por-sample-out" => opts.por_sample_out = Some(PathBuf::from(value)),
            "--public-key-out" => opts.public_key_out = Some(PathBuf::from(value)),
            "--signature-out" => opts.signature_out = Some(PathBuf::from(value)),
            _ => return Err(format!("unknown option: {key}")),
        }
    }
    let retention_epoch = opts
        .retention_epoch
        .ok_or_else(|| "missing required option --retention-epoch=<positive epoch>".to_owned())?;
    validate_council_signer_inputs(&opts)?;
    let descriptor = if let Some(id) = opts.chunker_profile_id {
        chunker_registry::lookup(ProfileId(id)).ok_or_else(|| {
            format!("unknown chunker profile id {id}; see sorafs/chunker_registry.md")
        })?
    } else {
        chunker_registry::default_descriptor()
    };
    let produce_hybrid_envelope = opts.hybrid_envelope_out.is_some()
        || opts.hybrid_envelope_json_out.is_some()
        || opts.hybrid_public_x25519.is_some()
        || opts.hybrid_public_kyber.is_some();
    if produce_hybrid_envelope {
        if opts.hybrid_public_x25519.is_none() {
            return Err(
                "hybrid manifest envelopes require --hybrid-recipient-x25519 or --hybrid-recipient-x25519-file"
                    .into(),
            );
        }
        if opts.hybrid_public_kyber.is_none() {
            return Err(
                "hybrid manifest envelopes require --hybrid-recipient-kyber or --hybrid-recipient-kyber-file"
                    .into(),
            );
        }
        ensure_metadata_entry(&mut opts.metadata, "manifest.requires_envelope", "true");
        let suite_label = HybridSuite::X25519MlKem768ChaCha20Poly1305.to_string();
        ensure_metadata_entry(&mut opts.metadata, "manifest.hybrid_suite", &suite_label);
    }
    if opts.manifest_signatures_out.is_some() && opts.manifest_out.is_none() {
        return Err(
            "--manifest-signatures-out requires --manifest-out=<path> to name the manifest file"
                .to_string(),
        );
    }
    let input_kind = if input_arg == "-" {
        InputKind::Stdin
    } else {
        let src_path = Path::new(&input_arg);
        if src_path.is_dir() {
            InputKind::Directory(src_path.to_path_buf())
        } else {
            InputKind::File(src_path.to_path_buf())
        }
    };
    if matches!(input_kind, InputKind::Stdin) && matches!(opts.plan_in, Some(JsonSource::Stdin)) {
        return Err("cannot read both payload and chunk fetch plan from stdin".into());
    }
    let (car_plan, mut payload) = match &input_kind {
        InputKind::Stdin => {
            let data = read_input(&input_arg)?;
            let plan = CarBuildPlan::single_file_with_profile(&data, descriptor.profile)
                .map_err(|err| format!("car planning failed: {err}"))?;
            (plan, data)
        }
        InputKind::File(_) => {
            let data = read_input(&input_arg)?;
            let plan = CarBuildPlan::single_file_with_profile(&data, descriptor.profile)
                .map_err(|err| format!("car planning failed: {err}"))?;
            (plan, data)
        }
        InputKind::Directory(root) => {
            CarBuildPlan::from_directory_with_profile(root.as_path(), descriptor.profile)
                .map_err(|err| format!("car planning failed: {err}"))?
        }
    };
    if let Some(source) = opts.plan_in.as_ref() {
        let plan_value = load_json_source(source)?;
        let parsed = chunk_fetch_plan_from_json(&plan_value)
            .map_err(|err| format!("failed to parse canonical chunk fetch plan: {err}"))?;
        if parsed.payload_digest != *car_plan.payload_digest.as_bytes() {
            return Err(
                "chunk fetch plan whole-payload digest does not match the packed payload"
                    .to_string(),
            );
        }
        let specs = parsed.chunk_fetch_specs;
        if specs.len() != car_plan.chunks.len() {
            return Err(format!(
                "chunk fetch specs length {} does not match computed plan length {}",
                specs.len(),
                car_plan.chunks.len()
            ));
        }
        for (index, (chunk, spec)) in car_plan.chunks.iter().zip(specs.iter()).enumerate() {
            if spec.chunk_index != index {
                return Err(format!(
                    "chunk fetch spec index {} does not match expected chunk index {}",
                    spec.chunk_index, index
                ));
            }
            if spec.offset != chunk.offset {
                return Err(format!(
                    "chunk fetch spec offset {} does not match computed offset {} for chunk {}",
                    spec.offset, chunk.offset, index
                ));
            }
            if spec.length != chunk.length {
                return Err(format!(
                    "chunk fetch spec length {} does not match computed length {} for chunk {}",
                    spec.length, chunk.length, index
                ));
            }
            if spec.digest != chunk.digest {
                return Err(format!(
                    "chunk fetch spec digest {} does not match computed digest {} for chunk {}",
                    hex::encode(spec.digest),
                    hex::encode(chunk.digest),
                    index
                ));
            }
        }
    }
    if car_plan.chunk_profile != descriptor.profile {
        return Err("computed chunk plan used unexpected profile".into());
    }
    let mut chunk_store = ChunkStore::with_profile(descriptor.profile);
    match &input_kind {
        InputKind::Directory(root) => {
            let mut source = DirectoryPayload::new(root.as_path(), &car_plan.files)
                .map_err(|err| format!("failed to reopen directory payload {root:?}: {err}"))?;
            chunk_store
                .ingest_plan_source(&car_plan, &mut source)
                .map_err(|err| format!("failed to ingest directory payload: {err}"))?;
            if opts.car_out.is_some() {
                payload.clear();
                payload.shrink_to_fit();
            }
        }
        InputKind::File(path) => {
            let mut source = FilePayload::open(path)
                .map_err(|err| format!("failed to reopen file payload {path:?}: {err}"))?;
            chunk_store
                .ingest_plan_source(&car_plan, &mut source)
                .map_err(|err| format!("failed to ingest file payload: {err}"))?;
            if opts.car_out.is_some() {
                payload.clear();
                payload.shrink_to_fit();
            }
        }
        InputKind::Stdin => {
            chunk_store
                .ingest_plan(&payload, &car_plan)
                .map_err(|err| format!("failed to ingest stdin payload: {err}"))?;
        }
    }
    if chunk_store.por_tree().chunks().len() != car_plan.chunks.len() {
        return Err("chunk store PoR layout diverged from CAR plan".into());
    }
    if car_plan.chunk_profile != descriptor.profile {
        return Err("computed chunk plan used unexpected profile".into());
    }
    let chunk_profile = ChunkingProfileV1::from_descriptor(descriptor);
    let car_stats = if let Some(path) = &opts.car_out {
        let file = open_output_file(path, "CAR archive")?;
        let mut writer = BufWriter::new(file);
        let stats = match &input_kind {
            InputKind::File(src) => {
                let file = File::open(src)
                    .map_err(|err| format!("failed to reopen input {src:?}: {err}"))?;
                let mut reader = BufReader::new(file);
                CarStreamingWriter::new(&car_plan)
                    .write_from_reader(&mut reader, &mut writer)
                    .map_err(|err| err.to_string())?
            }
            InputKind::Directory(root) => {
                let mut reader = DirectoryPlanReader::new(root.as_path(), &car_plan.files)
                    .map_err(|err| format!("failed to stream directory input {root:?}: {err}"))?;
                CarStreamingWriter::new(&car_plan)
                    .write_from_reader(&mut reader, &mut writer)
                    .map_err(|err| err.to_string())?
            }
            InputKind::Stdin => {
                let mut reader = Cursor::new(&payload);
                CarStreamingWriter::new(&car_plan)
                    .write_from_reader(&mut reader, &mut writer)
                    .map_err(|err| err.to_string())?
            }
        };
        writer
            .flush()
            .map_err(|err| format!("failed to flush {path:?}: {err}"))?;
        stats
    } else {
        let mut reader = Cursor::new(&payload);
        let mut sink = io::sink();
        CarStreamingWriter::new(&car_plan)
            .write_from_reader(&mut reader, &mut sink)
            .map_err(|err| err.to_string())?
    };
    if car_stats.chunk_profile != descriptor.profile {
        return Err("computed CAR used unexpected chunking profile".into());
    }
    let computed_root = car_stats
        .root_cids
        .first()
        .cloned()
        .ok_or_else(|| "CAR emission produced no root CID".to_string())?;
    if let Some(expected) = opts.root_cid.as_ref()
        && expected != &computed_root
    {
        return Err("provided --root-cid does not match computed CAR root".into());
    }
    if let Some(expected_codec) = opts.dag_codec
        && expected_codec != car_stats.dag_codec
    {
        return Err("provided --dag-codec does not match computed root codec".into());
    }
    let dag_codec = car_stats.dag_codec;
    let car_archive_digest = resolve_manifest_car_digest(&car_stats, opts.car_digest)?;
    let car_size = match opts.car_size {
        Some(expected) => {
            if expected != car_stats.car_size {
                return Err("provided --car-size does not match CAR output".into());
            }
            expected
        }
        None => car_stats.car_size,
    };
    if let Some(expected) = opts.car_cid.as_ref()
        && expected != &car_stats.car_cid
    {
        return Err("provided --car-cid does not match CAR output".into());
    }
    let mut por_proof_json: Option<Value> = None;
    let mut por_proof_verified = false;
    let mut por_samples: Option<Vec<Value>> = None;
    let mut por_samples_truncated = false;
    if let Some((chunk_idx, segment_idx, leaf_idx)) = opts.por_proof {
        let proof_result = match &input_kind {
            InputKind::Stdin => {
                let mut source = InMemoryPayload::new(&payload);
                chunk_store.por_tree().prove_leaf_with(
                    chunk_idx,
                    segment_idx,
                    leaf_idx,
                    &mut source,
                )
            }
            InputKind::File(path) => {
                let mut source = FilePayload::open(path)
                    .map_err(|err| format!("failed to reopen file payload {path:?}: {err}"))?;
                chunk_store.por_tree().prove_leaf_with(
                    chunk_idx,
                    segment_idx,
                    leaf_idx,
                    &mut source,
                )
            }
            InputKind::Directory(root) => {
                let mut source = DirectoryPayload::new(root.as_path(), &car_plan.files)
                    .map_err(|err| format!("failed to reopen directory payload {root:?}: {err}"))?;
                chunk_store.por_tree().prove_leaf_with(
                    chunk_idx,
                    segment_idx,
                    leaf_idx,
                    &mut source,
                )
            }
        }
        .map_err(|err| format!("failed to build PoR proof: {err}"))?;
        let proof = proof_result.ok_or_else(|| {
            format!(
                "invalid --por-proof indices chunk={chunk_idx} segment={segment_idx} leaf={leaf_idx}"
            )
        })?;
        let proof_value = proof_to_value(&proof);
        if let Some(path) = &opts.por_proof_out {
            let mut serialized = to_string_pretty(&proof_value)
                .map_err(|err| format!("failed to serialise PoR proof: {err}"))?;
            serialized.push('\n');
            write_json(path, &serialized)?;
        }
        por_proof_json = Some(proof_value);
    }
    if let Some(path) = &opts.por_proof_verify {
        let proof_bytes =
            fs::read(path).map_err(|err| format!("failed to read PoR proof {path:?}: {err}"))?;
        let proof_value: Value =
            norito::json::from_slice(&proof_bytes).map_err(|err| err.to_string())?;
        let proof = proof_from_value(&proof_value)?;
        if !proof.verify(chunk_store.por_tree().root()) {
            return Err("provided PoR proof does not verify against computed root".into());
        }
        por_proof_verified = true;
        if por_proof_json.is_none() {
            por_proof_json = Some(proof_value);
        }
    }
    if let Some(count) = opts.por_sample_count {
        let total_leaves = chunk_store.por_tree().leaf_count();
        if total_leaves == 0 {
            return Err("cannot sample PoR leaves from an empty tree".into());
        }
        let seed = opts.por_sample_seed.unwrap_or(0x9e3779b97f4a7c15);
        let samples_vec = match &input_kind {
            InputKind::Stdin => {
                let mut source = InMemoryPayload::new(&payload);
                chunk_store
                    .sample_leaves_with(count, seed, &mut source)
                    .map_err(|err| format!("failed to sample PoR leaves: {err}"))?
            }
            InputKind::File(path) => {
                let mut source = FilePayload::open(path)
                    .map_err(|err| format!("failed to reopen file payload {path:?}: {err}"))?;
                chunk_store
                    .sample_leaves_with(count, seed, &mut source)
                    .map_err(|err| format!("failed to sample PoR leaves: {err}"))?
            }
            InputKind::Directory(root) => {
                let mut source = DirectoryPayload::new(root.as_path(), &car_plan.files)
                    .map_err(|err| format!("failed to reopen directory payload {root:?}: {err}"))?;
                chunk_store
                    .sample_leaves_with(count, seed, &mut source)
                    .map_err(|err| format!("failed to sample PoR leaves: {err}"))?
            }
        };
        if samples_vec.is_empty() {
            return Err("cannot sample PoR leaves from an empty tree".into());
        }
        if count > total_leaves || samples_vec.len() < count {
            por_samples_truncated = true;
        }
        let proofs: Vec<Value> = samples_vec
            .into_iter()
            .map(|(flat, proof)| Value::Object(sample_to_map(flat, &proof)))
            .collect();
        if let Some(path) = &opts.por_sample_out {
            let mut serialized =
                to_string_pretty(&Value::Array(proofs.clone())).map_err(|err| err.to_string())?;
            serialized.push('\n');
            write_json(path, &serialized)?;
        }
        por_samples = Some(proofs);
    }
    let chunk_digest_sha3 = compute_chunk_digest_sha3(&car_plan.chunks);
    let mut manifest = ManifestBuilder::new()
        .root_cid(computed_root.clone())
        .dag_codec(DagCodecId(dag_codec))
        .chunking_profile(chunk_profile.clone())
        .chunk_digest_sha3_256(chunk_digest_sha3)
        .por_root(*chunk_store.por_tree().root())
        .content_length(car_plan.content_length)
        .car_digest(car_archive_digest)
        .car_size(car_size)
        .pin_policy(PinPolicy {
            min_replicas: opts.min_replicas.unwrap_or(3),
            storage_class: opts.storage_class.unwrap_or_default(),
            retention_epoch,
        })
        .governance(GovernanceProofs {
            council_signatures: opts.council_signatures.clone(),
        })
        .extend_aliases(opts.alias_claims)
        .extend_metadata(opts.metadata)
        .build()
        .map_err(|err| err.to_string())?;
    let council_signing_seed = opts.council_signing_seed.take();
    if let Some(seed) = council_signing_seed.as_ref() {
        attach_council_signature(&mut manifest, seed.as_bytes())?;
    }
    validate_completed_manifest(&manifest)?;
    let manifest_bytes = manifest.encode().map_err(|err| err.to_string())?;
    let manifest_digest = manifest.digest().map_err(|err| err.to_string())?;
    let manifest_filename = opts.manifest_out.as_ref().and_then(|path| {
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
    });
    let mut hybrid_output: Option<HybridEnvelopeArtefact> = None;
    if produce_hybrid_envelope {
        let (x25519, kyber) = match (
            opts.hybrid_public_x25519.as_ref(),
            opts.hybrid_public_kyber.as_ref(),
        ) {
            (Some(x25519), Some(kyber)) => (x25519, kyber),
            _ => {
                return Err(
                    "hybrid envelope requested without both validated recipient keys".into(),
                );
            }
        };
        let recipient = HybridPublicKey::from_bytes(x25519, kyber)
            .map_err(|err| format!("invalid hybrid recipient key material: {err}"))?;
        let aad = build_hybrid_manifest_aad(
            &manifest_digest,
            chunk_digest_sha3,
            manifest_filename.as_deref(),
        );
        let mut rng = rng();
        let envelope = encrypt_payload(&manifest_bytes, &aad, &recipient, &mut rng)
            .map_err(|err| format!("failed to encrypt hybrid payload envelope: {err}"))?;
        let envelope_bytes = to_bytes(&envelope)
            .map_err(|err| format!("failed to encode hybrid payload envelope: {err}"))?;
        hybrid_output = Some(HybridEnvelopeArtefact {
            envelope,
            bytes: envelope_bytes,
            aad,
        });
    }
    if let Some(path) = &opts.manifest_signatures_in {
        verify_manifest_signatures_file(
            path,
            descriptor,
            &manifest_digest,
            chunk_digest_sha3,
            manifest_filename.as_deref(),
        )?;
    }
    if let Some(path) = &opts.manifest_out {
        write_manifest(path, &manifest_bytes)?;
    }
    if let Some(path) = &opts.manifest_signatures_out {
        let seed = council_signing_seed.as_ref().ok_or_else(|| {
            "--manifest-signatures-out requires --council-signing-key-file to sign the final manifest digest"
                .to_owned()
        })?;
        let manifest_filename = manifest_filename.as_deref().ok_or_else(|| {
            "manifest filename unavailable; provide --manifest-out=<path>".to_string()
        })?;
        write_manifest_signatures_file(path, &manifest, seed, manifest_filename)?;
    }
    drop(council_signing_seed);
    if let Some(hybrid) = hybrid_output.as_ref() {
        if let Some(path) = &opts.hybrid_envelope_out {
            write_binary(path, &hybrid.bytes)?;
        }
        if let Some(path) = &opts.hybrid_envelope_json_out {
            let json_value = norito::json::to_value(&hybrid.envelope)
                .map_err(|err| format!("failed to encode hybrid envelope JSON: {err}"))?;
            let mut json_string = to_string_pretty(&json_value)
                .map_err(|err| format!("failed to render hybrid envelope JSON: {err}"))?;
            json_string.push('\n');
            write_json(path, &json_string)?;
        }
    }
    if let Some(path) = &opts.public_key_out {
        let first = manifest
            .governance
            .council_signatures
            .first()
            .ok_or_else(|| "manifest contains no council signatures".to_string())?;
        write_binary(path, &first.signer)?;
    }
    if let Some(path) = &opts.signature_out {
        let first = manifest
            .governance
            .council_signatures
            .first()
            .ok_or_else(|| "manifest contains no council signatures".to_string())?;
        write_binary(path, &first.signature)?;
    }
    let mut report = build_report(ReportContext {
        profile: &chunk_profile,
        plan: &car_plan,
        car_stats: &car_stats,
        root_cid: &computed_root,
        manifest: &manifest,
        manifest_bytes: &manifest_bytes,
        manifest_digest: &manifest_digest,
        por_tree: chunk_store.por_tree(),
    })?;
    let report_object = report
        .as_object_mut()
        .ok_or_else(|| "internal error: report root is not a JSON object".to_string())?;
    if por_proof_verified {
        report_object.insert("por_proof_verified".into(), Value::from(true));
    }
    if let Some(value) = por_proof_json {
        report_object.insert("por_proof".into(), value);
    }
    if let Some(samples) = por_samples {
        report_object.insert("por_samples".into(), Value::Array(samples));
    }
    if por_samples_truncated {
        report_object.insert("por_samples_truncated".into(), Value::from(true));
    }
    if let Some(path) = &opts.chunk_fetch_plan_out {
        let plan_text = chunk_fetch_plan_to_string(&car_plan)
            .map_err(|err| format!("failed to serialise chunk fetch plan: {err}"))?;
        write_json(path, &plan_text)?;
    }
    if let Some(hybrid) = hybrid_output.as_ref() {
        let mut obj = Map::new();
        obj.insert("suite".into(), Value::from(hybrid.envelope.suite.clone()));
        obj.insert(
            "nonce_hex".into(),
            Value::from(hex::encode(hybrid.envelope.nonce)),
        );
        obj.insert(
            "ciphertext_len".into(),
            Value::from(hybrid.envelope.ciphertext.len() as u64),
        );
        obj.insert(
            "ciphertext_blake3".into(),
            Value::from(hex::encode(
                blake3::hash(&hybrid.envelope.ciphertext).as_bytes(),
            )),
        );
        obj.insert("aad_hex".into(), Value::from(hex::encode(&hybrid.aad)));
        obj.insert(
            "encoded_base64".into(),
            Value::from(BASE64_STANDARD.encode(&hybrid.bytes)),
        );
        if let Some(path) = &opts.hybrid_envelope_out {
            obj.insert("binary_out".into(), Value::from(path.display().to_string()));
        }
        if let Some(path) = &opts.hybrid_envelope_json_out {
            obj.insert("json_out".into(), Value::from(path.display().to_string()));
        }
        report_object.insert("hybrid_envelope".into(), Value::Object(obj));
    }
    let mut report_string = to_string_pretty(&report)
        .map_err(|err| format!("failed to serialise JSON report: {err}"))?;
    report_string.push('\n');
    let mut report_written_to_stdout = false;
    if let Some(path) = &opts.json_out {
        if path == Path::new("-") {
            report_written_to_stdout = true;
        }
        write_json(path, &report_string)?;
    }
    if let Some(path) = &opts.por_json_out {
        let por_json = to_string_pretty(&tree_to_value(chunk_store.por_tree()))
            .map_err(|err| format!("failed to serialise PoR JSON: {err}"))?
            + "\n";
        write_json(path, &por_json)?;
    }
    if !report_written_to_stdout {
        print!("{report_string}");
        io::stdout()
            .flush()
            .map_err(|err| format!("failed to flush stdout: {err}"))?;
    }
    Ok(())
}
fn list_chunker_profiles(args: impl Iterator<Item = String>) -> Result<(), String> {
    let mut json_out: Option<PathBuf> = None;
    for arg in args {
        let (key, value) = split_option(&arg)?;
        match key {
            "--json-out" => json_out = Some(PathBuf::from(value)),
            _ => return Err(format!("unknown option: {key}")),
        }
    }
    let profiles: Vec<Value> = chunker_registry::registry()
        .iter()
        .map(descriptor_to_json)
        .collect();
    let json = to_string_pretty(&Value::Array(profiles))
        .map_err(|err| format!("failed to serialise JSON: {err}"))?
        + "\n";
    if let Some(path) = json_out {
        write_json(&path, &json)?;
        if path == Path::new("-") {
            return Ok(());
        }
    }
    print!("{json}");
    Ok(())
}
fn usage() -> &'static str {
    "usage: sorafs_manifest_builder <path|-> \
     [--root-cid=hex] (verifies computed root) \
     [--dag-codec=0x71] (verifies computed codec) \
     [--car-digest=hex] (defaults to computed full CARv2 archive BLAKE3-256; supplied values are verified) \
     [--car-size=bytes] (defaults to computed CAR size) \
     [--car-cid=hex] (verifies computed raw-encoded CAR CID) \
    [--chunker-profile-id=1 | --chunker-profile=sorafs.sf1@1.0.0] (choose registered chunker profile) \
     [--min-replicas=3] \
     [--storage-class=hot|warm|cold] \
     --retention-epoch=<positive epoch> (required) \
     [--alias=name:namespace:proofhex] \
     [--alias-file=name:namespace:path] \
     [--council-signature=signerhex:signaturehex|signaturehex (after --council-signature-public-key)] \
     [--council-signature-file=signerhex:path|path (after --council-signature-public-key)] \
     [--council-signature-public-key=hex] \
     [--council-signature-public-key-file=path] \
     [--council-signing-key-file=path] (owner-only file holding the raw 32-byte Ed25519 seed, by absolute path except on Windows; mutually exclusive with signature inputs) \
     [--public-key-out=path] \
     [--signature-out=path] \
     [--hybrid-recipient-x25519=hex|--hybrid-recipient-x25519-file=path] \
     [--hybrid-recipient-kyber=hex|--hybrid-recipient-kyber-file=path] \
     [--hybrid-envelope-out=path] \
     [--hybrid-envelope-json-out=path] \
     [--metadata=key:value] \
     [--manifest-out=path] \
     [--manifest-signatures-in=path] \
     [--manifest-signatures-out=path] (approval submission over final digest; requires --council-signing-key-file) \
     [--car-out=path] \
     [--json-out=path] \
     [--chunk-fetch-plan-out=path] \
     [--plan=sorafs.chunk_fetch_plan.v1.json|-] \
     [--por-json-out=path] \
     [--por-proof=chunk:segment:leaf] \
     [--por-proof-out=path] \
     [--por-proof-verify=path] \
     [--por-sample=count] \
     [--por-sample-seed=value] \
     [--por-sample-out=path]

usage: sorafs_manifest_builder --list-chunker-profiles [--json-out=path]"
}
struct ReportContext<'a> {
    profile: &'a ChunkingProfileV1,
    plan: &'a CarBuildPlan,
    car_stats: &'a sorafs_car::CarWriteStats,
    root_cid: &'a [u8],
    manifest: &'a sorafs_manifest::ManifestV1,
    manifest_bytes: &'a [u8],
    manifest_digest: &'a Hash,
    por_tree: &'a PorMerkleTree,
}
fn build_report(ctx: ReportContext<'_>) -> Result<Value, String> {
    let chunk_digests: Vec<Value> = ctx
        .plan
        .chunks
        .iter()
        .map(|chunk| {
            let mut obj = Map::new();
            obj.insert("offset".into(), Value::from(chunk.offset));
            obj.insert("length".into(), Value::from(chunk.length));
            obj.insert(
                "digest_blake3".into(),
                Value::from(hex::encode(chunk.digest)),
            );
            Value::Object(obj)
        })
        .collect();
    let chunk_fetch_specs =
        try_chunk_fetch_specs_to_json(ctx.plan).map_err(|err| err.to_string())?;
    let mut chunking_obj = Map::new();
    chunking_obj.insert(
        "namespace".into(),
        Value::from(ctx.profile.namespace.clone()),
    );
    chunking_obj.insert("name".into(), Value::from(ctx.profile.name.clone()));
    chunking_obj.insert("semver".into(), Value::from(ctx.profile.semver.clone()));
    chunking_obj.insert(
        "handle".into(),
        Value::from(format!(
            "{}.{}@{}",
            ctx.profile.namespace, ctx.profile.name, ctx.profile.semver
        )),
    );
    chunking_obj.insert("profile_id".into(), Value::from(ctx.profile.profile_id.0));
    let alias_values: Vec<Value> = ctx
        .profile
        .aliases
        .iter()
        .cloned()
        .map(Value::from)
        .collect();
    chunking_obj.insert("profile_aliases".into(), Value::Array(alias_values.clone()));
    chunking_obj.insert("min_size".into(), Value::from(ctx.profile.min_size as u64));
    chunking_obj.insert(
        "target_size".into(),
        Value::from(ctx.profile.target_size as u64),
    );
    chunking_obj.insert("max_size".into(), Value::from(ctx.profile.max_size as u64));
    chunking_obj.insert(
        "break_mask".into(),
        Value::from(format!("0x{:04x}", ctx.profile.break_mask)),
    );
    chunking_obj.insert(
        "multihash_code".into(),
        Value::from(ctx.profile.multihash_code),
    );
    let mut pin_policy_obj = Map::new();
    pin_policy_obj.insert(
        "min_replicas".into(),
        Value::from(ctx.manifest.pin_policy.min_replicas as u64),
    );
    pin_policy_obj.insert(
        "storage_class".into(),
        Value::from(format!("{:?}", ctx.manifest.pin_policy.storage_class)),
    );
    pin_policy_obj.insert(
        "retention_epoch".into(),
        Value::from(ctx.manifest.pin_policy.retention_epoch),
    );
    let alias_claims: Vec<Value> = ctx
        .manifest
        .alias_claims
        .iter()
        .map(|alias| {
            let mut obj = Map::new();
            obj.insert("name".into(), Value::from(alias.name.clone()));
            obj.insert("namespace".into(), Value::from(alias.namespace.clone()));
            obj.insert("proof_hex".into(), Value::from(hex::encode(&alias.proof)));
            Value::Object(obj)
        })
        .collect();
    let metadata_entries: Vec<Value> = ctx
        .manifest
        .metadata
        .iter()
        .map(|entry| {
            let mut obj = Map::new();
            obj.insert("key".into(), Value::from(entry.key.clone()));
            obj.insert("value".into(), Value::from(entry.value.clone()));
            Value::Object(obj)
        })
        .collect();
    let mut manifest_obj = Map::new();
    manifest_obj.insert("version".into(), Value::from(ctx.manifest.version));
    manifest_obj.insert(
        "root_cid_hex".into(),
        Value::from(hex::encode(&ctx.manifest.root_cid)),
    );
    manifest_obj.insert("dag_codec".into(), Value::from(ctx.manifest.dag_codec.0));
    manifest_obj.insert(
        "handle".into(),
        Value::from(format!(
            "{}.{}@{}",
            ctx.profile.namespace, ctx.profile.name, ctx.profile.semver
        )),
    );
    manifest_obj.insert("profile_aliases".into(), Value::Array(alias_values));
    manifest_obj.insert(
        "content_length".into(),
        Value::from(ctx.manifest.content_length),
    );
    manifest_obj.insert(
        "chunk_digest_sha3_256_hex".into(),
        Value::from(hex::encode(ctx.manifest.chunk_digest_sha3_256)),
    );
    manifest_obj.insert(
        "por_root_hex".into(),
        Value::from(hex::encode(ctx.manifest.por_root)),
    );
    manifest_obj.insert(
        "car_digest_hex".into(),
        Value::from(hex::encode(ctx.manifest.car_digest)),
    );
    manifest_obj.insert(
        "car_cid_hex".into(),
        Value::from(hex::encode(&ctx.car_stats.car_cid)),
    );
    manifest_obj.insert("car_size".into(), Value::from(ctx.manifest.car_size));
    manifest_obj.insert("pin_policy".into(), Value::Object(pin_policy_obj));
    manifest_obj.insert(
        "digest_hex".into(),
        Value::from(hex::encode(ctx.manifest_digest.as_bytes())),
    );
    manifest_obj.insert(
        "manifest_hex".into(),
        Value::from(hex::encode(ctx.manifest_bytes)),
    );
    manifest_obj.insert(
        "manifest_len".into(),
        Value::from(ctx.manifest_bytes.len() as u64),
    );
    manifest_obj.insert("alias_claims".into(), Value::Array(alias_claims));
    manifest_obj.insert("metadata".into(), Value::Array(metadata_entries));
    let council_entries: Vec<Value> = ctx
        .manifest
        .governance
        .council_signatures
        .iter()
        .map(|sig| {
            let mut obj = Map::new();
            obj.insert("signer_hex".into(), Value::from(hex::encode(sig.signer)));
            obj.insert(
                "signature_hex".into(),
                Value::from(hex::encode(&sig.signature)),
            );
            Value::Object(obj)
        })
        .collect();
    manifest_obj.insert("council_signatures".into(), Value::Array(council_entries));
    let mut report_obj = Map::new();
    report_obj.insert(
        "schema".into(),
        Value::from(MANIFEST_BUILDER_REPORT_SCHEMA_V1),
    );
    report_obj.insert("chunking".into(), Value::Object(chunking_obj));
    report_obj.insert("chunk_digests".into(), Value::Array(chunk_digests));
    report_obj.insert("chunk_fetch_specs".into(), chunk_fetch_specs);
    report_obj.insert(
        "payload_digest_hex".into(),
        Value::from(hex::encode(ctx.plan.payload_digest.as_bytes())),
    );
    report_obj.insert("car_size".into(), Value::from(ctx.car_stats.car_size));
    report_obj.insert(
        "car_payload_digest_hex".into(),
        Value::from(hex::encode(ctx.car_stats.car_payload_digest.as_bytes())),
    );
    report_obj.insert(
        "car_archive_digest_hex".into(),
        Value::from(hex::encode(ctx.car_stats.car_archive_digest.as_bytes())),
    );
    report_obj.insert(
        "car_cid_hex".into(),
        Value::from(hex::encode(&ctx.car_stats.car_cid)),
    );
    report_obj.insert(
        "car_root_hex".into(),
        Value::from(hex::encode(ctx.root_cid)),
    );
    report_obj.insert("dag_codec".into(), Value::from(ctx.car_stats.dag_codec));
    report_obj.insert("manifest".into(), Value::Object(manifest_obj));
    report_obj.insert(
        "manifest_digest_hex".into(),
        Value::from(hex::encode(ctx.manifest_digest.as_bytes())),
    );
    report_obj.insert(
        "manifest_size".into(),
        Value::from(ctx.manifest_bytes.len() as u64),
    );
    report_obj.insert(
        "chunk_count".into(),
        Value::from(ctx.plan.chunks.len() as u64),
    );
    report_obj.insert(
        "por_root_hex".into(),
        Value::from(hex::encode(ctx.por_tree.root())),
    );
    report_obj.insert(
        "por_chunk_count".into(),
        Value::from(ctx.por_tree.chunks().len() as u64),
    );
    Ok(Value::Object(report_obj))
}
fn descriptor_to_json(descriptor: &chunker_registry::ChunkerProfileDescriptor) -> Value {
    let mut obj = Map::new();
    obj.insert("profile_id".into(), Value::from(descriptor.id.0 as u64));
    obj.insert("namespace".into(), Value::from(descriptor.namespace));
    obj.insert("name".into(), Value::from(descriptor.name));
    obj.insert("semver".into(), Value::from(descriptor.semver));
    obj.insert(
        "min_size".into(),
        Value::from(descriptor.profile.min_size as u64),
    );
    obj.insert(
        "target_size".into(),
        Value::from(descriptor.profile.target_size as u64),
    );
    obj.insert(
        "max_size".into(),
        Value::from(descriptor.profile.max_size as u64),
    );
    obj.insert(
        "break_mask".into(),
        Value::from(format!("0x{:04x}", descriptor.profile.break_mask)),
    );
    obj.insert(
        "multihash_code".into(),
        Value::from(descriptor.multihash_code),
    );
    Value::Object(obj)
}
fn read_input(path: &str) -> Result<Vec<u8>, String> {
    if path == "-" {
        let mut buf = Vec::new();
        io::stdin()
            .read_to_end(&mut buf)
            .map_err(|err| format!("failed to read stdin: {err}"))?;
        return Ok(buf);
    }
    let path_ref = Path::new(path);
    let mut file = File::open(path_ref).map_err(|err| format!("failed to open {path}: {err}"))?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf)
        .map_err(|err| format!("failed to read {path}: {err}"))?;
    Ok(buf)
}
fn load_json_source(source: &JsonSource) -> Result<Value, String> {
    match source {
        JsonSource::File(path) => {
            let bytes = fs::read(path)
                .map_err(|err| format!("failed to read chunk fetch plan {path:?}: {err}"))?;
            norito::json::from_slice(&bytes)
                .map_err(|err| format!("failed to parse JSON from {path:?}: {err}"))
        }
        JsonSource::Stdin => {
            let mut buf = Vec::new();
            io::stdin()
                .read_to_end(&mut buf)
                .map_err(|err| format!("failed to read chunk fetch plan from stdin: {err}"))?;
            norito::json::from_slice(&buf)
                .map_err(|err| format!("failed to parse JSON chunk fetch plan from stdin: {err}"))
        }
    }
}
#[derive(Default)]
struct Options {
    plan_in: Option<JsonSource>,
    root_cid: Option<Vec<u8>>,
    dag_codec: Option<u64>,
    car_digest: Option<[u8; 32]>,
    car_size: Option<u64>,
    car_cid: Option<Vec<u8>>,
    chunker_profile_id: Option<u32>,
    min_replicas: Option<u16>,
    storage_class: Option<StorageClass>,
    retention_epoch: Option<u64>,
    alias_claims: Vec<AliasClaim>,
    metadata: Vec<(String, String)>,
    council_signatures: Vec<sorafs_manifest::CouncilSignature>,
    council_signature_public: Option<Vec<u8>>,
    council_signing_seed: Option<CouncilSigningSeed>,
    public_key_out: Option<PathBuf>,
    signature_out: Option<PathBuf>,
    hybrid_public_x25519: Option<Vec<u8>>,
    hybrid_public_kyber: Option<Vec<u8>>,
    hybrid_envelope_out: Option<PathBuf>,
    hybrid_envelope_json_out: Option<PathBuf>,
    manifest_out: Option<PathBuf>,
    manifest_signatures_out: Option<PathBuf>,
    car_out: Option<PathBuf>,
    json_out: Option<PathBuf>,
    por_json_out: Option<PathBuf>,
    chunk_fetch_plan_out: Option<PathBuf>,
    por_proof: Option<(usize, usize, usize)>,
    por_proof_out: Option<PathBuf>,
    por_proof_verify: Option<PathBuf>,
    por_sample_count: Option<usize>,
    por_sample_seed: Option<u64>,
    por_sample_out: Option<PathBuf>,
    manifest_signatures_in: Option<PathBuf>,
}
enum InputKind {
    Stdin,
    File(PathBuf),
    Directory(PathBuf),
}
const HYBRID_MANIFEST_AAD_DOMAIN: &[u8] = b"sorafs.hybrid.manifest.v1";
fn resolve_manifest_car_digest(
    car_stats: &CarWriteStats,
    provided: Option<[u8; 32]>,
) -> Result<[u8; 32], String> {
    let computed = *car_stats.car_archive_digest.as_bytes();
    if let Some(provided) = provided {
        if provided != computed {
            return Err(
                "provided --car-digest does not match the full canonical CARv2 archive".into(),
            );
        }
        return Ok(provided);
    }
    Ok(computed)
}
struct HybridEnvelopeArtefact {
    envelope: HybridPayloadEnvelopeV1,
    bytes: Vec<u8>,
    aad: Vec<u8>,
}
fn parse_hex_vec(value: &str) -> Result<Vec<u8>, String> {
    if value.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::with_capacity(value.len().div_ceil(2));
    let bytes = value.as_bytes();
    let mut idx = 0;
    if !value.len().is_multiple_of(2) {
        let nibble = decode_hex_nibble(bytes[0])?;
        out.push(nibble);
        idx = 1;
    }
    while idx < bytes.len() {
        let hi = decode_hex_nibble(bytes[idx])?;
        let lo = decode_hex_nibble(bytes[idx + 1])?;
        out.push((hi << 4) | lo);
        idx += 2;
    }
    Ok(out)
}
fn parse_alias_hex(value: &str) -> Result<AliasClaim, String> {
    let mut parts = value.splitn(3, ':');
    let name = parts
        .next()
        .ok_or_else(|| "alias requires name:namespace:proofhex".to_string())?;
    let namespace = parts
        .next()
        .ok_or_else(|| "alias requires name:namespace:proofhex".to_string())?;
    let proof_hex = parts
        .next()
        .ok_or_else(|| "alias requires name:namespace:proofhex".to_string())?;
    Ok(AliasClaim {
        name: name.to_string(),
        namespace: namespace.to_string(),
        proof: parse_hex_vec(proof_hex)?,
    })
}
fn push_council_signature(opts: &mut Options, value: &str) -> Result<(), String> {
    if value.contains(':') {
        opts.council_signatures.push(parse_signature_hex(value)?);
        return Ok(());
    }
    let signer_bytes = opts.council_signature_public.clone().ok_or_else(|| {
        "provide --council-signature-public-key before --council-signature without signer"
            .to_string()
    })?;
    let signature = parse_hex_vec(value)?;
    opts.council_signatures
        .push(build_council_signature(signer_bytes, signature)?);
    Ok(())
}
fn push_council_signature_file(opts: &mut Options, value: &str) -> Result<(), String> {
    if value.contains(':') {
        opts.council_signatures.push(parse_signature_file(value)?);
        return Ok(());
    }
    let signer_bytes = opts.council_signature_public.clone().ok_or_else(|| {
        "provide --council-signature-public-key before --council-signature-file without signer"
            .to_string()
    })?;
    let signature = read_file_bytes(value)?;
    opts.council_signatures
        .push(build_council_signature(signer_bytes, signature)?);
    Ok(())
}
fn parse_alias_file(value: &str) -> Result<AliasClaim, String> {
    let mut parts = value.splitn(3, ':');
    let name = parts
        .next()
        .ok_or_else(|| "alias-file requires name:namespace:path".to_string())?;
    let namespace = parts
        .next()
        .ok_or_else(|| "alias-file requires name:namespace:path".to_string())?;
    let path = parts
        .next()
        .ok_or_else(|| "alias-file requires name:namespace:path".to_string())?;
    let proof = read(path).map_err(|err| format!("failed to read alias proof {path}: {err}"))?;
    Ok(AliasClaim {
        name: name.to_string(),
        namespace: namespace.to_string(),
        proof,
    })
}
fn parse_metadata(value: &str) -> Result<(String, String), String> {
    let (key, val) = value
        .split_once(':')
        .ok_or_else(|| "metadata requires key:value".to_string())?;
    Ok((key.to_string(), val.to_string()))
}
fn parse_signature_hex(value: &str) -> Result<sorafs_manifest::CouncilSignature, String> {
    let (signer_hex, sig_hex) = value
        .split_once(':')
        .ok_or_else(|| "council-signature requires signerhex:signaturehex".to_string())?;
    build_council_signature(parse_hex_vec(signer_hex)?, parse_hex_vec(sig_hex)?)
}
fn parse_signature_file(value: &str) -> Result<sorafs_manifest::CouncilSignature, String> {
    let (signer_hex, path) = value
        .split_once(':')
        .ok_or_else(|| "council-signature-file requires signerhex:path".to_string())?;
    build_council_signature(parse_hex_vec(signer_hex)?, read_file_bytes(path)?)
}
fn build_council_signature(
    signer_bytes: Vec<u8>,
    signature: Vec<u8>,
) -> Result<sorafs_manifest::CouncilSignature, String> {
    if signer_bytes.len() != 32 {
        return Err("council-signature public key must be 32 bytes".into());
    }
    let mut signer = [0u8; 32];
    signer.copy_from_slice(&signer_bytes);
    Ok(sorafs_manifest::CouncilSignature { signer, signature })
}
fn validate_council_signer_inputs(opts: &Options) -> Result<(), String> {
    if opts.manifest_signatures_out.is_some() && opts.council_signing_seed.is_none() {
        return Err(
            "--manifest-signatures-out requires --council-signing-key-file to sign the final manifest digest"
                .into(),
        );
    }
    if opts.council_signing_seed.is_some() {
        if !opts.council_signatures.is_empty() || opts.council_signature_public.is_some() {
            return Err(
                "--council-signing-key-file is mutually exclusive with council signature and public-key inputs"
                    .into(),
            );
        }
        return Ok(());
    }
    if opts.council_signatures.is_empty() {
        return Err(
            "specify at least one --council-signature or --council-signing-key-file".into(),
        );
    }
    if opts.council_signature_public.is_some() && opts.council_signatures.len() != 1 {
        return Err(
            "when using --council-signature-public-key, provide exactly one --council-signature"
                .into(),
        );
    }
    Ok(())
}
fn attach_council_signature(
    manifest: &mut ManifestV1,
    seed: &[u8; COUNCIL_SIGNING_KEY_SEED_BYTES],
) -> Result<(), String> {
    if !manifest.governance.council_signatures.is_empty() {
        return Err("refusing to replace existing manifest council signatures".into());
    }
    let unsigned_bytes = manifest
        .encode()
        .map_err(|error| format!("failed to encode unsigned manifest for signing: {error}"))?;
    let digest = blake3::hash(&unsigned_bytes);
    let signing_key = SigningKey::from_bytes(seed);
    manifest
        .governance
        .council_signatures
        .push(CouncilSignature {
            signer: signing_key.verifying_key().to_bytes(),
            signature: signing_key.sign(digest.as_bytes()).to_bytes().to_vec(),
        });
    Ok(())
}
fn validate_completed_manifest(manifest: &ManifestV1) -> Result<(), String> {
    let constraints = PinPolicyConstraints {
        require_council_signatures: true,
        ..PinPolicyConstraints::default()
    };
    validate_manifest(manifest, &constraints)
        .map_err(|error| format!("completed manifest failed canonical validation: {error}"))
}
/// Read the council signing seed that `--council-signing-key-file` names, on every platform
/// but Windows, where `council_key_windows` reads it under native custody.
///
/// The file goes through [`iroha_crypto::secret_file`]: an absolute path, through directories
/// that no other account can write and no link that another account could have placed, to a
/// regular file with one name that only its owner can access. It holds the raw
/// [`COUNCIL_SIGNING_KEY_SEED_BYTES`]-byte Ed25519 seed and nothing else. Every buffer that held
/// the seed is wiped when it is dropped, and no error repeats the path or a byte of the file.
#[cfg(not(windows))]
fn read_council_signing_key_file(path: &Path) -> Result<CouncilSigningSeed, String> {
    let bytes = iroha_crypto::secret_file::read(path)
        .map_err(|error| format!("invalid --council-signing-key-file: {error}"))?;
    let mut seed = CouncilSigningSeed([0_u8; COUNCIL_SIGNING_KEY_SEED_BYTES]);
    if bytes.len() != seed.0.len() {
        return Err(format!(
            "council signing key file must contain exactly {COUNCIL_SIGNING_KEY_SEED_BYTES} raw bytes"
        ));
    }
    seed.0.copy_from_slice(&bytes);
    Ok(seed)
}
fn read_file_bytes(path: &str) -> Result<Vec<u8>, String> {
    fs::read(path).map_err(|err| format!("failed to read {path}: {err}"))
}
fn set_unique_vec(target: &mut Option<Vec<u8>>, value: Vec<u8>, flag: &str) -> Result<(), String> {
    if let Some(existing) = target.as_ref() {
        if existing != &value {
            return Err(format!(
                "{flag} specified multiple times with different values"
            ));
        }
        return Ok(());
    }
    *target = Some(value);
    Ok(())
}
fn ensure_metadata_entry(metadata: &mut Vec<(String, String)>, key: &str, value: &str) {
    if metadata
        .iter()
        .any(|(existing_key, _)| existing_key.eq_ignore_ascii_case(key))
    {
        return;
    }
    metadata.push((key.to_string(), value.to_string()));
}
fn build_hybrid_manifest_aad(
    manifest_digest: &Hash,
    chunk_digest_sha3: [u8; 32],
    manifest_filename: Option<&str>,
) -> Vec<u8> {
    let mut aad = Vec::with_capacity(
        HYBRID_MANIFEST_AAD_DOMAIN.len()
            + manifest_digest.as_bytes().len()
            + chunk_digest_sha3.len()
            + manifest_filename.map_or(0, |name| 4 + name.len()),
    );
    aad.extend_from_slice(HYBRID_MANIFEST_AAD_DOMAIN);
    aad.extend_from_slice(manifest_digest.as_bytes());
    aad.extend_from_slice(&chunk_digest_sha3);
    if let Some(name) = manifest_filename {
        let name_bytes = name.as_bytes();
        aad.extend_from_slice(&(name_bytes.len() as u32).to_be_bytes());
        aad.extend_from_slice(name_bytes);
    }
    aad
}
fn parse_hex_array(value: &str) -> Result<[u8; 32], String> {
    let vec = parse_hex_vec(value)?;
    if vec.len() != 32 {
        return Err("expected 32-byte hex string".into());
    }
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&vec);
    Ok(arr)
}
fn parse_u64(value: &str) -> Result<u64, String> {
    if let Some(stripped) = value.strip_prefix("0x") {
        require_canonical_hex_unsigned(stripped, "u64")?;
        u64::from_str_radix(stripped, 16).map_err(|err| err.to_string())
    } else {
        require_canonical_unsigned_decimal(value, "u64")?;
        value.parse::<u64>().map_err(|err| err.to_string())
    }
}
fn parse_u32(value: &str) -> Result<u32, String> {
    if let Some(stripped) = value.strip_prefix("0x") {
        require_canonical_hex_unsigned(stripped, "u32")?;
        u32::from_str_radix(stripped, 16).map_err(|err| err.to_string())
    } else {
        require_canonical_unsigned_decimal(value, "u32")?;
        value.parse::<u32>().map_err(|err| err.to_string())
    }
}
fn parse_u16(value: &str) -> Result<u16, String> {
    if let Some(stripped) = value.strip_prefix("0x") {
        require_canonical_hex_unsigned(stripped, "u16")?;
        u16::from_str_radix(stripped, 16).map_err(|err| err.to_string())
    } else {
        require_canonical_unsigned_decimal(value, "u16")?;
        value.parse::<u16>().map_err(|err| err.to_string())
    }
}
#[cfg(test)]
fn parse_u128(value: &str) -> Result<u128, String> {
    if let Some(stripped) = value.strip_prefix("0x") {
        require_canonical_hex_unsigned(stripped, "u128")?;
        u128::from_str_radix(stripped, 16).map_err(|err| err.to_string())
    } else {
        require_canonical_unsigned_decimal(value, "u128")?;
        value.parse::<u128>().map_err(|err| err.to_string())
    }
}
fn parse_nonzero_usize_decimal(value: &str, label: &str) -> Result<usize, String> {
    require_canonical_unsigned_decimal(value, label)?;
    let parsed = value
        .parse::<usize>()
        .map_err(|err| format!("{label} value out of range: {err}"))?;
    if parsed == 0 {
        return Err(format!("{label} must be greater than zero"));
    }
    Ok(parsed)
}
fn parse_profile_handle(value: &str, label: &str) -> Result<String, String> {
    if value.is_empty() {
        return Err(format!("{label} must not be empty"));
    }
    if value != value.trim() {
        return Err(format!(
            "{label} must not contain leading or trailing whitespace"
        ));
    }
    Ok(value.to_string())
}
fn require_canonical_unsigned_decimal(value: &str, label: &str) -> Result<(), String> {
    let bytes = value.as_bytes();
    if !bytes.is_empty()
        && bytes.iter().all(u8::is_ascii_digit)
        && (bytes.len() == 1 || bytes[0] != b'0')
    {
        Ok(())
    } else {
        Err(format!(
            "{label} value must be a canonical unsigned decimal integer or lowercase 0x-prefixed hex"
        ))
    }
}
fn require_canonical_hex_unsigned(value: &str, label: &str) -> Result<(), String> {
    let bytes = value.as_bytes();
    if !bytes.is_empty()
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte))
        && (bytes.len() == 1 || bytes[0] != b'0')
    {
        Ok(())
    } else {
        Err(format!(
            "{label} value must be a canonical unsigned decimal integer or lowercase 0x-prefixed hex"
        ))
    }
}
fn parse_storage_class(value: &str) -> Result<StorageClass, String> {
    match value.to_ascii_lowercase().as_str() {
        "hot" => Ok(StorageClass::Hot),
        "warm" => Ok(StorageClass::Warm),
        "cold" => Ok(StorageClass::Cold),
        other => Err(format!("unknown storage class: {other}")),
    }
}
fn decode_hex_nibble(byte: u8) -> Result<u8, String> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(format!("invalid hex digit: {}", byte as char)),
    }
}
fn compute_chunk_digest_sha3(chunks: &[CarChunk]) -> [u8; 32] {
    compute_chunk_plan_digest_sha3(chunks)
}
struct DirectoryPlanReader<'a> {
    root: &'a Path,
    files: &'a [FilePlan],
    file_index: usize,
    current: Option<BufReader<File>>, // active file reader
    remaining_in_file: u64,
}
impl<'a> DirectoryPlanReader<'a> {
    fn new(root: &'a Path, files: &'a [FilePlan]) -> io::Result<Self> {
        let mut reader = Self {
            root,
            files,
            file_index: 0,
            current: None,
            remaining_in_file: 0,
        };
        reader.ensure_reader()?;
        Ok(reader)
    }
    fn ensure_reader(&mut self) -> io::Result<()> {
        while self.current.is_none() && self.file_index < self.files.len() {
            self.open_current_file()?;
            if self.remaining_in_file == 0 {
                self.finish_current_file();
            }
        }
        Ok(())
    }
    fn open_current_file(&mut self) -> io::Result<()> {
        let entry = self
            .files
            .get(self.file_index)
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "plan exhausted"))?;
        let abs_path = resolve_plan_path(self.root, &entry.path);
        let file = File::open(&abs_path)?;
        let metadata = file.metadata()?;
        if metadata.len() != entry.size {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "file {} size changed (expected {} bytes, found {} bytes)",
                    abs_path.display(),
                    entry.size,
                    metadata.len()
                ),
            ));
        }
        self.remaining_in_file = entry.size;
        self.current = Some(BufReader::new(file));
        Ok(())
    }
    fn finish_current_file(&mut self) {
        self.current = None;
        self.remaining_in_file = 0;
        self.file_index += 1;
    }
}
impl Read for DirectoryPlanReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            if self.file_index >= self.files.len() {
                return Ok(0);
            }
            if self.current.is_none() {
                self.ensure_reader()?;
                if self.current.is_none() {
                    return Ok(0);
                }
            }
            if self.remaining_in_file == 0 {
                self.finish_current_file();
                continue;
            }
            let buffer_len = u64::try_from(buf.len())
                .map_err(|_| io::Error::other("read buffer length exceeds u64"))?;
            let to_read = usize::try_from(self.remaining_in_file.min(buffer_len))
                .map_err(|_| io::Error::other("directory read length exceeds host width"))?;
            let reader = self.current.as_mut().ok_or_else(|| {
                io::Error::other("directory plan reader lost its current file handle")
            })?;
            let read = reader.read(&mut buf[..to_read])?;
            if read == 0 {
                let entry = &self.files[self.file_index];
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    format!(
                        "file {} ended before reaching expected size {} bytes",
                        display_plan_path(&entry.path),
                        entry.size
                    ),
                ));
            }
            let read = u64::try_from(read)
                .map_err(|_| io::Error::other("directory read count exceeds u64"))?;
            self.remaining_in_file = self.remaining_in_file.checked_sub(read).ok_or_else(|| {
                io::Error::other("directory reader consumed beyond the planned file size")
            })?;
            if self.remaining_in_file == 0 {
                self.finish_current_file();
            }
            return usize::try_from(read)
                .map_err(|_| io::Error::other("directory read count exceeds host width"));
        }
    }
}
fn resolve_plan_path(root: &Path, components: &[String]) -> PathBuf {
    let mut path = root.to_path_buf();
    for component in components {
        path.push(component);
    }
    path
}
fn display_plan_path(components: &[String]) -> String {
    if components.is_empty() {
        ".".to_owned()
    } else {
        components.join("/")
    }
}
fn verify_manifest_signatures_file(
    path: &Path,
    descriptor: &chunker_registry::ChunkerProfileDescriptor,
    manifest_digest: &Hash,
    chunk_digest_sha3: [u8; 32],
    manifest_filename: Option<&str>,
) -> Result<(), String> {
    let file = File::open(path)
        .map_err(|err| format!("failed to open manifest signatures {path:?}: {err}"))?;
    let mut contents = Vec::new();
    file.take((MAX_COUNCIL_ENVELOPE_BYTES + 1) as u64)
        .read_to_end(&mut contents)
        .map_err(|err| format!("failed to read manifest signatures {path:?}: {err}"))?;
    if contents.len() > MAX_COUNCIL_ENVELOPE_BYTES {
        return Err("manifest signatures envelope exceeds the 1 MiB approval limit".into());
    }
    let evidence = verify_council_submission(&contents, manifest_filename)?;
    let profile = format!(
        "{}.{}@{}",
        descriptor.namespace, descriptor.name, descriptor.semver
    );
    if evidence.profile() != profile {
        return Err("manifest signatures profile does not match expected profile".into());
    }
    if evidence.manifest_digest() != manifest_digest.as_bytes()
        || evidence.chunk_digest() != &chunk_digest_sha3
    {
        return Err(
            "manifest signatures digest does not match computed manifest or chunk plan".into(),
        );
    }
    Ok(())
}
fn write_manifest_signatures_file(
    path: &Path,
    manifest: &sorafs_manifest::ManifestV1,
    seed: &CouncilSigningSeed,
    manifest_filename: &str,
) -> Result<(), String> {
    validate_completed_manifest(manifest)?;
    let manifest_digest = manifest.digest().map_err(|err| err.to_string())?;
    let mut root = Map::new();
    let profile_handle = format!(
        "{}.{}@{}",
        manifest.chunking.namespace, manifest.chunking.name, manifest.chunking.semver
    );
    let profile_aliases = vec![Value::from(profile_handle.clone())];
    root.insert("profile".to_owned(), Value::from(profile_handle));
    root.insert("profile_aliases".to_owned(), Value::Array(profile_aliases));
    root.insert(
        "manifest".to_owned(),
        Value::from(manifest_filename.to_owned()),
    );
    root.insert(
        "manifest_blake3".to_owned(),
        Value::from(hex::encode(manifest_digest.as_bytes())),
    );
    root.insert(
        "chunk_digest_sha3_256".to_owned(),
        Value::from(hex::encode(manifest.chunk_digest_sha3_256)),
    );
    // Embedded signatures authenticate the manifest with its signature list removed.
    // Approval authenticates the final registered bytes, so it needs a fresh signature.
    let signing_key = SigningKey::from_bytes(seed.as_bytes());
    let signer = signing_key.verifying_key().to_bytes();
    let signature = signing_key.sign(manifest_digest.as_bytes());
    let signer_multihash = PublicKey::from_bytes(Algorithm::Ed25519, &signer)
        .map_err(|err| format!("invalid approval signer: {err}"))?
        .to_string();
    let mut entry = Map::new();
    entry.insert("algorithm".to_owned(), Value::from("ed25519"));
    entry.insert("signer".to_owned(), Value::from(hex::encode(signer)));
    entry.insert(
        "signature".to_owned(),
        Value::from(hex::encode(signature.to_bytes())),
    );
    entry.insert("signer_multihash".to_owned(), Value::from(signer_multihash));
    root.insert(
        "signatures".to_owned(),
        Value::Array(vec![Value::Object(entry)]),
    );
    let mut serialized = to_string_pretty(&Value::Object(root))
        .map_err(|err| format!("failed to serialise manifest signatures JSON: {err}"))?;
    serialized.push('\n');
    verify_council_submission(serialized.as_bytes(), Some(manifest_filename))?;
    write_json(path, &serialized)
}
fn write_manifest(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if path == Path::new("-") {
        io::stdout()
            .write_all(bytes)
            .map_err(|err| format!("failed to write manifest to stdout: {err}"))?;
        return Ok(());
    }
    let mut file = open_output_file(path, "manifest")?;
    file.write_all(bytes)
        .map_err(|err| format!("failed to write {path:?}: {err}"))
}
fn write_json(path: &Path, report: &str) -> Result<(), String> {
    if path == Path::new("-") {
        io::stdout()
            .write_all(report.as_bytes())
            .map_err(|err| format!("failed to write JSON to stdout: {err}"))?;
        return Ok(());
    }
    let mut file = open_output_file(path, "JSON report")?;
    file.write_all(report.as_bytes())
        .map_err(|err| format!("failed to write JSON report {path:?}: {err}"))
}
fn write_binary(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if path == Path::new("-") {
        io::stdout()
            .write_all(bytes)
            .map_err(|err| format!("failed to write binary output to stdout: {err}"))?;
        return Ok(());
    }
    let mut file = open_output_file(path, "binary output")?;
    file.write_all(bytes)
        .map_err(|err| format!("failed to write {path:?}: {err}"))
}
#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;
    use tempfile::{NamedTempFile, TempDir, tempdir};
    const SMALL_ORDER_ED25519: [u8; 32] = [
        1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0,
    ];
    const NONCANONICAL_ED25519_IDENTITY: [u8; 32] = [
        0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0x7f,
    ];
    fn canonical_tempdir() -> (TempDir, PathBuf) {
        let temp = tempdir().expect("tempdir");
        let path = temp.path().canonicalize().expect("canonical tempdir");
        (temp, path)
    }
    /// A canonical temporary directory that only its owner can enter or write, whatever the
    /// process umask is: the secret reader refuses a file below a directory that another
    /// account can write.
    #[cfg(not(windows))]
    fn owner_only_tempdir() -> (TempDir, PathBuf) {
        let (temp, path) = canonical_tempdir();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700))
                .expect("restrict test directory");
        }
        (temp, path)
    }
    /// Create `name` under `directory` as an owner-only file that holds `bytes`.
    #[cfg(not(windows))]
    fn write_council_key_fixture(directory: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let path = directory.join(name);
        let mut original =
            iroha_fs::RetainedFile::create_new_private(&path).expect("create council key fixture");
        original
            .file_mut()
            .write_all(bytes)
            .expect("write council key fixture");
        original
            .file()
            .sync_all()
            .expect("flush council key fixture");
        original.revalidate().expect("retain council key fixture");
        path
    }
    fn unsigned_test_manifest() -> sorafs_manifest::ManifestV1 {
        let descriptor = chunker_registry::default_descriptor();
        ManifestBuilder::new()
            .root_cid(sorafs_manifest::canonical_manifest_root_cid([0xAA; 32]))
            .dag_codec(DagCodecId(0x71))
            .chunking_profile(ChunkingProfileV1::from_descriptor(descriptor))
            .chunk_digest_sha3_256([0xAC; 32])
            .por_root([0xAD; 32])
            .content_length(17)
            .car_digest([0x42; 32])
            .car_size(97)
            .pin_policy(PinPolicy {
                min_replicas: 3,
                storage_class: StorageClass::Hot,
                retention_epoch: 1,
            })
            .build()
            .expect("build test manifest")
    }
    fn manifest_with_council_signature(
        signer: [u8; 32],
        signature: Vec<u8>,
    ) -> sorafs_manifest::ManifestV1 {
        let mut manifest = unsigned_test_manifest();
        manifest.governance.council_signatures =
            vec![sorafs_manifest::CouncilSignature { signer, signature }];
        manifest
    }
    #[test]
    fn argument_errors_show_an_option_name_and_never_another_word() {
        let bare_key = "45".repeat(32);
        assert_eq!(
            shown_argument("--council-signing-key-file=/run/council/key"),
            "--council-signing-key-file"
        );
        assert_eq!(shown_argument(&bare_key), "<argument>");
        assert_eq!(split_option("--plan=-"), Ok(("--plan", "-")));
        for secret in [
            bare_key.as_str(),
            "RUVFRUVFRUVFRUVFRUVFRUVFRUVFRUVFRUVFRUVFRUU=",
        ] {
            let error = list_chunker_profiles([secret.to_owned()].into_iter())
                .expect_err("a bare word is not an option");
            assert_eq!(error, "expected key=value option, got: <argument>");
            let error = list_chunker_profiles([format!("--no-such-option={secret}")].into_iter())
                .expect_err("an unknown option is refused");
            assert_eq!(error, "unknown option: --no-such-option");
        }
    }
    #[test]
    fn usage_uses_cargo_binary_name() {
        let text = usage();
        assert!(text.contains("sorafs_manifest_builder <path|->"));
        assert!(text.contains("sorafs_manifest_builder --list-chunker-profiles"));
        assert!(text.contains("full CARv2 archive BLAKE3-256"));
        assert!(text.contains("--council-signing-key-file=path"));
        assert!(text.contains("raw 32-byte Ed25519 seed"));
        assert!(!text.contains("--council-signing-key="));
        assert!(!text.contains("sorafs-manifest-builder"));
    }
    #[test]
    fn manifest_car_digest_binds_full_archive_and_rejects_payload_section() {
        let payload = b"archive-digest-hard-cut".to_vec();
        let plan = CarBuildPlan::single_file_with_profile(
            &payload,
            chunker_registry::default_descriptor().profile,
        )
        .expect("plan");
        let mut archive = Vec::new();
        let mut reader = Cursor::new(&payload);
        let stats = CarStreamingWriter::new(&plan)
            .write_from_reader(&mut reader, &mut archive)
            .expect("write canonical CARv2 archive");
        let full_archive_digest = *blake3::hash(&archive).as_bytes();
        let payload_section_digest = *stats.car_payload_digest.as_bytes();
        assert_eq!(
            *stats.car_archive_digest.as_bytes(),
            full_archive_digest,
            "writer archive digest must cover every CARv2 byte"
        );
        assert_ne!(
            payload_section_digest, full_archive_digest,
            "CARv1 payload-section and full CARv2 archive digests must remain distinct"
        );
        assert_eq!(
            resolve_manifest_car_digest(&stats, None).expect("default manifest digest"),
            full_archive_digest
        );
        assert_eq!(
            resolve_manifest_car_digest(&stats, Some(full_archive_digest))
                .expect("matching archive digest"),
            full_archive_digest
        );
        let error = resolve_manifest_car_digest(&stats, Some(payload_section_digest))
            .expect_err("payload-section digest must be rejected");
        assert!(
            error.contains("full canonical CARv2 archive"),
            "unexpected digest mismatch error: {error}"
        );
    }
    #[test]
    fn generated_council_signature_validates_and_binds_manifest_digest() {
        let mut manifest = unsigned_test_manifest();
        attach_council_signature(&mut manifest, &[0xAB; 32]).expect("sign manifest");
        validate_completed_manifest(&manifest).expect("validate signed manifest");
        assert_eq!(manifest.governance.council_signatures.len(), 1);
        manifest.content_length += 1;
        let error = validate_completed_manifest(&manifest)
            .expect_err("manifest mutation must invalidate the generated signature");
        assert!(
            error.contains("failed verification"),
            "unexpected mutation error: {error}"
        );
    }
    #[test]
    fn completed_manifest_rejects_invalid_council_signature() {
        let signing_key = SigningKey::from_bytes(&[0xAB; 32]);
        let manifest =
            manifest_with_council_signature(signing_key.verifying_key().to_bytes(), vec![0xCD; 64]);
        let error = validate_completed_manifest(&manifest)
            .expect_err("invalid completed signature must fail closed");
        assert!(
            error.contains("council signature"),
            "unexpected signature error: {error}"
        );
    }
    #[cfg(windows)]
    #[test]
    fn council_signing_key_file_requires_exact_raw_seed() {
        assert!(
            read_council_signing_key_file(Path::new(""))
                .err()
                .expect("empty signing key path must fail")
                .contains("requires a regular file path")
        );
        let (_temp, temp_path) = canonical_tempdir();
        assert!(
            read_council_signing_key_file(&temp_path)
                .err()
                .expect("directory signing key path must fail")
                .contains("regular file")
        );
        for size in [0, 31, 33, 4096] {
            let key_path = &council_key_windows::write_fixture(
                &temp_path,
                &format!("size-{size}.seed"),
                &vec![0xA5; size],
            );
            let error = read_council_signing_key_file(key_path)
                .err()
                .expect("non-32-byte key file must fail");
            assert!(
                error.contains("exactly 32 raw bytes"),
                "unexpected key-size error for {size} bytes: {error}"
            );
        }
        let key_path = &council_key_windows::write_fixture(&temp_path, "valid.seed", &[0xA5; 32]);
        let seed = read_council_signing_key_file(key_path).expect("read canonical signing seed");
        assert_eq!(seed.as_bytes(), &[0xA5; 32]);
    }
    #[cfg(not(windows))]
    #[test]
    fn council_signing_key_file_requires_exact_raw_seed() {
        const REFUSAL: &str = "invalid --council-signing-key-file: ";
        for relative in ["", "-", "council.seed"] {
            assert_eq!(
                read_council_signing_key_file(Path::new(relative))
                    .err()
                    .expect("relative signing key path must fail"),
                format!("{REFUSAL}secret file path must be absolute")
            );
        }
        let (_temp, temp_path) = owner_only_tempdir();
        for not_a_file in [temp_path.clone(), temp_path.join("absent.seed")] {
            assert!(
                read_council_signing_key_file(&not_a_file)
                    .err()
                    .expect("a directory or an absent file must fail")
                    .starts_with(REFUSAL)
            );
        }
        let empty = write_council_key_fixture(&temp_path, "size-0.seed", &[]);
        assert_eq!(
            read_council_signing_key_file(&empty)
                .err()
                .expect("empty key file must fail"),
            format!("{REFUSAL}secret file must not be empty")
        );
        for size in [1, 31, 33, 64, 4096] {
            let key_path = write_council_key_fixture(
                &temp_path,
                &format!("size-{size}.seed"),
                &vec![0xA5; size],
            );
            let error = read_council_signing_key_file(&key_path)
                .err()
                .expect("non-32-byte key file must fail");
            assert_eq!(
                error, "council signing key file must contain exactly 32 raw bytes",
                "unexpected key-size error for {size} bytes"
            );
        }
        let key_path = write_council_key_fixture(&temp_path, "valid.seed", &[0xA5; 32]);
        let seed = read_council_signing_key_file(&key_path).expect("read canonical signing seed");
        assert_eq!(seed.as_bytes(), &[0xA5; 32]);
    }
    #[test]
    fn council_signing_key_input_conflicts_with_detached_signer_inputs() {
        let opts = Options {
            council_signing_seed: Some(CouncilSigningSeed([0xA5; 32])),
            council_signatures: vec![CouncilSignature {
                signer: [0x11; 32],
                signature: vec![0x22; 64],
            }],
            ..Options::default()
        };
        assert!(
            validate_council_signer_inputs(&opts)
                .expect_err("conflicting signer inputs must fail")
                .contains("mutually exclusive")
        );
        let opts = Options {
            council_signing_seed: Some(CouncilSigningSeed([0xA5; 32])),
            council_signature_public: Some(vec![0x11; 32]),
            ..Options::default()
        };
        assert!(
            validate_council_signer_inputs(&opts)
                .expect_err("conflicting public key input must fail")
                .contains("mutually exclusive")
        );
    }
    #[test]
    fn approval_envelope_output_requires_signing_custody_before_payload_io() {
        let mut opts = Options {
            manifest_signatures_out: Some(PathBuf::from("approval.json")),
            council_signatures: vec![CouncilSignature {
                signer: [0x11; 32],
                signature: vec![0x22; 64],
            }],
            ..Options::default()
        };
        assert!(
            validate_council_signer_inputs(&opts)
                .expect_err("detached signatures cannot authorize a different final digest")
                .contains("requires --council-signing-key-file")
        );
        opts.council_signatures.clear();
        opts.council_signing_seed = Some(CouncilSigningSeed([0xAB; 32]));
        validate_council_signer_inputs(&opts).expect("explicit signing custody");
    }
    #[cfg(unix)]
    #[test]
    fn council_signing_key_file_rejects_symlinks_hardlinks_and_permissive_modes() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};
        const REFUSAL: &str = "invalid --council-signing-key-file: ";
        let refused = |path: &Path, case: &str| -> String {
            read_council_signing_key_file(path)
                .err()
                .unwrap_or_else(|| panic!("{case} must fail"))
        };
        let accepted = |path: &Path, case: &str| {
            let seed = read_council_signing_key_file(path)
                .unwrap_or_else(|error| panic!("{case} must load: {error}"));
            assert_eq!(seed.as_bytes(), &[0xA5; 32], "{case}");
        };
        let (_temp, temp_path) = owner_only_tempdir();
        let key_path = write_council_key_fixture(&temp_path, "council.seed", &[0xA5; 32]);
        accepted(&key_path, "owner-only key");
        let symlink_path = temp_path.join("council-link.seed");
        symlink(&key_path, &symlink_path).expect("create key symlink");
        assert!(refused(&symlink_path, "key symlink").starts_with(REFUSAL));
        let hardlink_path = temp_path.join("council-hardlink.seed");
        fs::hard_link(&key_path, &hardlink_path).expect("create key hard link");
        assert!(refused(&key_path, "multiply-linked key").starts_with(REFUSAL));
        fs::remove_file(&hardlink_path).expect("remove key hard link");
        accepted(&key_path, "key with one link again");
        for shared in [0o640, 0o604, 0o660, 0o644] {
            fs::set_permissions(&key_path, fs::Permissions::from_mode(shared))
                .expect("share signing key");
            assert_eq!(
                refused(&key_path, "key that other accounts can access"),
                format!("{REFUSAL}private file requires current ownership and mode 0400 or 0600"),
                "mode {shared:o}"
            );
        }
        fs::set_permissions(&key_path, fs::Permissions::from_mode(0o400))
            .expect("make signing key read-only");
        accepted(&key_path, "read-only owner key");
        fs::set_permissions(&temp_path, fs::Permissions::from_mode(0o770))
            .expect("share key directory");
        assert!(refused(&key_path, "key below a group-writable directory").starts_with(REFUSAL));
        fs::set_permissions(&temp_path, fs::Permissions::from_mode(0o700))
            .expect("restrict key directory");
        accepted(&key_path, "key below an owner-only directory again");
    }
    #[cfg(unix)]
    #[test]
    fn council_signing_key_file_rejects_symlinked_parent() {
        use std::os::unix::fs::{DirBuilderExt as _, symlink};
        let (_temp, temp_path) = owner_only_tempdir();
        let real_parent = temp_path.join("real");
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&real_parent)
            .expect("create real parent");
        let key_path = write_council_key_fixture(&real_parent, "council.seed", &[0xA5; 32]);
        let linked_parent = temp_path.join("linked");
        symlink(&real_parent, &linked_parent).expect("create parent symlink");
        assert!(
            read_council_signing_key_file(&linked_parent.join("council.seed"))
                .err()
                .expect("symlinked key parent must fail")
                .starts_with("invalid --council-signing-key-file: ")
        );
        let seed = read_council_signing_key_file(&key_path).expect("read through the real parent");
        assert_eq!(seed.as_bytes(), &[0xA5; 32]);
    }
    #[test]
    fn numeric_parsers_reject_noncanonical_unsigned_tokens() {
        assert_eq!(parse_u64("0").expect("u64 zero"), 0);
        assert_eq!(parse_u64("42").expect("u64 decimal"), 42);
        assert_eq!(parse_u64("0x0").expect("u64 hex zero"), 0);
        assert_eq!(parse_u64("0xff").expect("u64 hex"), 255);
        assert_eq!(parse_u32("1").expect("u32"), 1);
        assert_eq!(parse_u16("3").expect("u16"), 3);
        assert_eq!(
            parse_u128("340282366920938463463374607431768211455").expect("u128"),
            u128::MAX
        );
        for value in [
            "", "00", "01", "+1", " 1", "1 ", "0Xff", "0x", "0x01", "0xFF",
        ] {
            let err = parse_u64(value).expect_err("noncanonical u64 token must fail");
            assert!(
                err.contains("canonical unsigned"),
                "unexpected u64 error for {value:?}: {err}"
            );
        }
        let overflow = parse_u16("65536").expect_err("u16 overflow must fail");
        assert!(
            overflow.contains("too large") || overflow.contains("out of range"),
            "unexpected overflow error: {overflow}"
        );
    }
    #[test]
    fn por_sample_count_rejects_zero_and_noncanonical_tokens() {
        assert_eq!(
            parse_nonzero_usize_decimal("3", "--por-sample").expect("sample count"),
            3
        );
        for value in ["", "0", "03", "+3", " 3", "3 ", "0x3"] {
            let err = parse_nonzero_usize_decimal(value, "--por-sample")
                .expect_err("invalid sample count must fail");
            assert!(
                err.contains("greater than zero") || err.contains("canonical unsigned"),
                "unexpected sample count error for {value:?}: {err}"
            );
        }
    }
    #[test]
    fn parse_profile_handle_rejects_empty_and_padded_handles() {
        assert_eq!(
            parse_profile_handle("sorafs.sf1@1.0.0", "--chunker-profile")
                .expect("canonical handle"),
            "sorafs.sf1@1.0.0"
        );
        for value in ["", " sorafs.sf1@1.0.0", "sorafs.sf1@1.0.0 "] {
            let err = parse_profile_handle(value, "--chunker-profile")
                .expect_err("invalid profile handle must fail");
            assert!(
                err.contains("empty") || err.contains("whitespace"),
                "unexpected profile handle error for {value:?}: {err}"
            );
        }
    }
    #[test]
    fn manifest_signatures_file_rejects_all_zero_signature_material() {
        let descriptor = chunker_registry::default_descriptor();
        let profile = format!(
            "{}.{}@{}",
            descriptor.namespace, descriptor.name, descriptor.semver
        );
        let manifest_digest = Hash::from_bytes([0x33; 32]);
        let chunk_digest_sha3 = [0x44; 32];
        let signing_key = SigningKey::from_bytes(&[0xAB; 32]);
        let signer_bytes = signing_key.verifying_key().to_bytes();
        let public_key = PublicKey::from_bytes(Algorithm::Ed25519, &signer_bytes)
            .expect("test signer public key should parse");
        let mut entry = Map::new();
        entry.insert("algorithm".to_owned(), Value::from("ed25519"));
        entry.insert("signer".to_owned(), Value::from(hex::encode(signer_bytes)));
        entry.insert("signature".to_owned(), Value::from(hex::encode([0u8; 64])));
        entry.insert(
            "signer_multihash".to_owned(),
            Value::from(public_key.to_string()),
        );
        let mut root = Map::new();
        root.insert("profile".to_owned(), Value::from(profile.clone()));
        root.insert(
            "profile_aliases".to_owned(),
            Value::Array(vec![Value::from(profile)]),
        );
        root.insert("manifest".to_owned(), Value::from("manifest.norito"));
        root.insert(
            "manifest_blake3".to_owned(),
            Value::from(hex::encode(manifest_digest.as_bytes())),
        );
        root.insert(
            "chunk_digest_sha3_256".to_owned(),
            Value::from(hex::encode(chunk_digest_sha3)),
        );
        root.insert(
            "signatures".to_owned(),
            Value::Array(vec![Value::Object(entry)]),
        );
        let file = NamedTempFile::new().expect("temp file");
        let json = to_string_pretty(&Value::Object(root)).expect("signature json");
        fs::write(file.path(), json).expect("write signature json");
        let err = verify_manifest_signatures_file(
            file.path(),
            descriptor,
            &manifest_digest,
            chunk_digest_sha3,
            Some("manifest.norito"),
        )
        .expect_err("all-zero signature material must be rejected");
        assert!(err.contains("all zero"), "unexpected error: {err}");
    }
    #[test]
    fn manifest_signatures_file_rejects_malformed_signature_r() {
        let descriptor = chunker_registry::default_descriptor();
        let profile = format!(
            "{}.{}@{}",
            descriptor.namespace, descriptor.name, descriptor.semver
        );
        let manifest_digest = Hash::from_bytes([0x33; 32]);
        let chunk_digest_sha3 = [0x44; 32];
        let signing_key = SigningKey::from_bytes(&[0xAB; 32]);
        let signer_bytes = signing_key.verifying_key().to_bytes();
        let public_key = PublicKey::from_bytes(Algorithm::Ed25519, &signer_bytes)
            .expect("test signer public key should parse");
        for (label, replacement_r) in [
            ("small-order", SMALL_ORDER_ED25519),
            ("noncanonical", NONCANONICAL_ED25519_IDENTITY),
        ] {
            let mut signature = signing_key.sign(manifest_digest.as_bytes()).to_bytes();
            signature[..32].copy_from_slice(&replacement_r);
            let mut entry = Map::new();
            entry.insert("algorithm".to_owned(), Value::from("ed25519"));
            entry.insert("signer".to_owned(), Value::from(hex::encode(signer_bytes)));
            entry.insert("signature".to_owned(), Value::from(hex::encode(signature)));
            entry.insert(
                "signer_multihash".to_owned(),
                Value::from(public_key.to_string()),
            );
            let mut root = Map::new();
            root.insert("profile".to_owned(), Value::from(profile.clone()));
            root.insert(
                "profile_aliases".to_owned(),
                Value::Array(vec![Value::from(profile.clone())]),
            );
            root.insert("manifest".to_owned(), Value::from("manifest.norito"));
            root.insert(
                "manifest_blake3".to_owned(),
                Value::from(hex::encode(manifest_digest.as_bytes())),
            );
            root.insert(
                "chunk_digest_sha3_256".to_owned(),
                Value::from(hex::encode(chunk_digest_sha3)),
            );
            root.insert(
                "signatures".to_owned(),
                Value::Array(vec![Value::Object(entry)]),
            );
            let file = NamedTempFile::new().expect("temp file");
            let json = to_string_pretty(&Value::Object(root)).expect("signature json");
            fs::write(file.path(), json).expect("write signature json");
            let err = verify_manifest_signatures_file(
                file.path(),
                descriptor,
                &manifest_digest,
                chunk_digest_sha3,
                Some("manifest.norito"),
            )
            .expect_err("malformed signature R must fail verification");
            assert!(
                err.contains("invalid council signature material"),
                "{label} signature R produced unexpected error: {err}"
            );
        }
    }
    #[test]
    fn manifest_signatures_file_rejects_invalid_signer_fallback_multihash() {
        let descriptor = chunker_registry::default_descriptor();
        let profile = format!(
            "{}.{}@{}",
            descriptor.namespace, descriptor.name, descriptor.semver
        );
        let manifest_digest = Hash::from_bytes([0x33; 32]);
        let chunk_digest_sha3 = [0x44; 32];
        let signing_key = SigningKey::from_bytes(&[0xAB; 32]);
        let signature = signing_key.sign(manifest_digest.as_bytes()).to_bytes();
        for (label, signer_bytes) in [
            ("small-order", SMALL_ORDER_ED25519),
            ("noncanonical", NONCANONICAL_ED25519_IDENTITY),
        ] {
            let signer_hex = hex::encode(signer_bytes);
            let mut entry = Map::new();
            entry.insert("algorithm".to_owned(), Value::from("ed25519"));
            entry.insert("signer".to_owned(), Value::from(signer_hex.clone()));
            entry.insert("signature".to_owned(), Value::from(hex::encode(signature)));
            entry.insert(
                "signer_multihash".to_owned(),
                Value::from(format!("hex:{signer_hex}")),
            );
            let mut root = Map::new();
            root.insert("profile".to_owned(), Value::from(profile.clone()));
            root.insert(
                "profile_aliases".to_owned(),
                Value::Array(vec![Value::from(profile.clone())]),
            );
            root.insert("manifest".to_owned(), Value::from("manifest.norito"));
            root.insert(
                "manifest_blake3".to_owned(),
                Value::from(hex::encode(manifest_digest.as_bytes())),
            );
            root.insert(
                "chunk_digest_sha3_256".to_owned(),
                Value::from(hex::encode(chunk_digest_sha3)),
            );
            root.insert(
                "signatures".to_owned(),
                Value::Array(vec![Value::Object(entry)]),
            );
            let file = NamedTempFile::new().expect("temp file");
            let json = to_string_pretty(&Value::Object(root)).expect("signature json");
            fs::write(file.path(), json).expect("write signature json");
            let err = verify_manifest_signatures_file(
                file.path(),
                descriptor,
                &manifest_digest,
                chunk_digest_sha3,
                Some("manifest.norito"),
            )
            .expect_err("invalid signer material must fail closed");
            assert!(
                err.contains("invalid council signature signer"),
                "{label} signer produced unexpected error: {err}"
            );
        }
    }
    #[test]
    fn manifest_signatures_writer_rejects_invalid_signer_material() {
        let seed = CouncilSigningSeed([0xAB; 32]);
        for (label, signer_bytes) in [
            ("small-order", SMALL_ORDER_ED25519),
            ("noncanonical", NONCANONICAL_ED25519_IDENTITY),
        ] {
            let manifest = manifest_with_council_signature(signer_bytes, vec![0xCD; 64]);
            let file = NamedTempFile::new().expect("temp file");
            let err =
                write_manifest_signatures_file(file.path(), &manifest, &seed, "manifest.norito")
                    .expect_err("invalid signer material must fail closed");
            assert!(
                err.starts_with("completed manifest failed canonical validation:")
                    && err.contains("council signer at index 0 is invalid"),
                "{label} signer produced unexpected error: {err}"
            );
        }
    }
    #[test]
    fn manifest_signatures_writer_reader_roundtrip_binds_final_manifest() {
        let (_temp, root) = canonical_tempdir();
        let path = root.join("approval.json");
        let seed = CouncilSigningSeed([0xAB; 32]);
        let mut manifest = unsigned_test_manifest();
        let unsigned_digest = manifest.digest().unwrap();
        attach_council_signature(&mut manifest, seed.as_bytes()).unwrap();
        let final_digest = manifest.digest().unwrap();
        assert_ne!(final_digest, unsigned_digest);
        let canonical_manifest = manifest.encode().unwrap();
        write_manifest_signatures_file(&path, &manifest, &seed, "manifest.norito").unwrap();
        verify_manifest_signatures_file(
            &path,
            chunker_registry::default_descriptor(),
            &final_digest,
            manifest.chunk_digest_sha3_256,
            Some("manifest.norito"),
        )
        .expect("approval signature verifies against the registered final digest");
        assert_eq!(manifest.encode().unwrap(), canonical_manifest);
        let envelope: Value = norito::json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            envelope["manifest_blake3"].as_str(),
            Some(hex::encode(final_digest.as_bytes()).as_str())
        );
        let signing_key = SigningKey::from_bytes(seed.as_bytes());
        assert_eq!(
            envelope["chunk_digest_sha3_256"].as_str(),
            Some(hex::encode(manifest.chunk_digest_sha3_256).as_str())
        );
        assert_eq!(
            envelope["signatures"][0]["signer"].as_str(),
            Some(hex::encode(signing_key.verifying_key().to_bytes()).as_str())
        );
        let approval = signing_key.sign(final_digest.as_bytes());
        assert_eq!(
            envelope["signatures"][0]["signature"].as_str(),
            Some(hex::encode(approval.to_bytes()).as_str())
        );
        assert_ne!(
            envelope["signatures"][0]["signature"].as_str(),
            Some(hex::encode(&manifest.governance.council_signatures[0].signature).as_str())
        );
        assert!(
            verify_manifest_signatures_file(
                &path,
                chunker_registry::default_descriptor(),
                &unsigned_digest,
                manifest.chunk_digest_sha3_256,
                Some("manifest.norito"),
            )
            .unwrap_err()
            .contains("does not match computed")
        );
    }
    #[test]
    fn manifest_signatures_reader_requires_exact_profile_even_with_expected_alias() {
        let (_temp, root) = canonical_tempdir();
        let path = root.join("approval.json");
        let seed = CouncilSigningSeed([0xAB; 32]);
        let mut manifest = unsigned_test_manifest();
        attach_council_signature(&mut manifest, seed.as_bytes()).unwrap();
        let digest = manifest.digest().unwrap();
        write_manifest_signatures_file(&path, &manifest, &seed, "manifest.to").unwrap();
        let verify = || {
            verify_manifest_signatures_file(
                &path,
                chunker_registry::default_descriptor(),
                &digest,
                manifest.chunk_digest_sha3_256,
                Some("manifest.to"),
            )
        };
        verify().expect("canonical writer profile is accepted");
        let mut envelope: Value = norito::json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let profile = envelope["profile"].as_str().unwrap().to_owned();
        assert_eq!(
            envelope["profile_aliases"][0].as_str(),
            Some(profile.as_str()),
            "the expected profile remains present in the aliases"
        );
        envelope
            .as_object_mut()
            .unwrap()
            .insert("profile".into(), Value::from("sorafs.other@1.0.0"));
        fs::write(&path, to_string_pretty(&envelope).unwrap()).unwrap();
        assert!(
            verify().unwrap_err().contains("profile is not registered"),
            "an alias must not substitute for the canonical approval profile"
        );
        envelope
            .as_object_mut()
            .unwrap()
            .insert("profile".into(), Value::from(profile));
        fs::write(&path, to_string_pretty(&envelope).unwrap()).unwrap();
        verify().expect("restoring only the canonical profile restores acceptance");
    }
    #[test]
    fn manifest_signatures_writer_and_reader_reject_noncanonical_filenames() {
        let (_temp, root) = canonical_tempdir();
        let path = root.join("approval.json");
        let seed = CouncilSigningSeed([0xAB; 32]);
        let mut manifest = unsigned_test_manifest();
        attach_council_signature(&mut manifest, seed.as_bytes()).unwrap();
        let digest = manifest.digest().unwrap();
        write_manifest_signatures_file(&path, &manifest, &seed, "manifest.to").unwrap();
        let original = fs::read(&path).unwrap();
        let envelope: Value = norito::json::from_slice(&original).unwrap();
        for name in [
            String::new(),
            " manifest.to".into(),
            "manifest.to ".into(),
            "\u{a0}manifest.to".into(),
            "manifest\n.to".into(),
            "manifest\t.to".into(),
            "manifest\0.to".into(),
            "m".repeat(255 + 1),
            "é".repeat(128),
        ] {
            fs::write(&path, &original).unwrap();
            assert!(
                write_manifest_signatures_file(&path, &manifest, &seed, &name)
                    .unwrap_err()
                    .contains("filename must be canonical"),
                "writer accepted {name:?}"
            );
            assert_eq!(
                fs::read(&path).unwrap(),
                original,
                "refusal modified the output"
            );
            let mut malformed = envelope.clone();
            malformed
                .as_object_mut()
                .unwrap()
                .insert("manifest".into(), Value::from(name.clone()));
            fs::write(&path, to_string_pretty(&malformed).unwrap()).unwrap();
            for expected in [None, Some(name.as_str())] {
                assert!(
                    verify_manifest_signatures_file(
                        &path,
                        chunker_registry::default_descriptor(),
                        &digest,
                        manifest.chunk_digest_sha3_256,
                        expected,
                    )
                    .unwrap_err()
                    .contains("filename must be canonical"),
                    "reader accepted {name:?}"
                );
            }
        }
    }
    #[test]
    fn manifest_signatures_filename_bounds_and_optional_field_match_approval() {
        let (_temp, root) = canonical_tempdir();
        let path = root.join("approval.json");
        let seed = CouncilSigningSeed([0xAB; 32]);
        let mut manifest = unsigned_test_manifest();
        attach_council_signature(&mut manifest, seed.as_bytes()).unwrap();
        let digest = manifest.digest().unwrap();
        let verify = |expected: Option<&str>| {
            verify_manifest_signatures_file(
                &path,
                chunker_registry::default_descriptor(),
                &digest,
                manifest.chunk_digest_sha3_256,
                expected,
            )
        };
        for name in ["m".into(), "manifest é.to".into(), "m".repeat(255)] {
            write_manifest_signatures_file(&path, &manifest, &seed, &name).unwrap();
            verify(Some(name.as_str())).expect("canonical filename roundtrip");
        }
        let mut envelope: Value = norito::json::from_slice(&fs::read(&path).unwrap()).unwrap();
        envelope.as_object_mut().unwrap().remove("manifest");
        fs::write(&path, to_string_pretty(&envelope).unwrap()).unwrap();
        verify(None).expect("Core permits the optional manifest label to be absent");
        envelope
            .as_object_mut()
            .unwrap()
            .insert("manifest".into(), Value::from(7_u64));
        fs::write(&path, to_string_pretty(&envelope).unwrap()).unwrap();
        assert!(
            verify(None)
                .unwrap_err()
                .contains("filename must be a string")
        );
    }
    #[test]
    fn manifest_signatures_reader_rejects_tampering_and_unsigned_signature_reuse() {
        let (_temp, root) = canonical_tempdir();
        let path = root.join("approval.json");
        let seed = CouncilSigningSeed([0xAB; 32]);
        let mut manifest = unsigned_test_manifest();
        attach_council_signature(&mut manifest, seed.as_bytes()).unwrap();
        let digest = manifest.digest().unwrap();
        write_manifest_signatures_file(&path, &manifest, &seed, "manifest.norito").unwrap();
        let original: Value = norito::json::from_slice(&fs::read(&path).unwrap()).unwrap();
        for field in [
            "signature",
            "signer",
            "manifest_blake3",
            "chunk_digest_sha3_256",
        ] {
            let mut envelope = original.clone();
            let object = envelope.as_object_mut().unwrap();
            match field {
                "signature" | "signer" => {
                    let entry = object
                        .get_mut("signatures")
                        .unwrap()
                        .as_array_mut()
                        .unwrap()[0]
                        .as_object_mut()
                        .unwrap();
                    let replacement = if field == "signature" {
                        hex::encode(&manifest.governance.council_signatures[0].signature)
                    } else {
                        hex::encode(
                            SigningKey::from_bytes(&[0xCD; 32])
                                .verifying_key()
                                .to_bytes(),
                        )
                    };
                    entry.insert(field.into(), Value::from(replacement));
                }
                _ => {
                    object.insert(field.into(), Value::from(hex::encode([0xCD; 32])));
                }
            }
            fs::write(&path, to_string_pretty(&envelope).unwrap()).unwrap();
            assert!(
                verify_manifest_signatures_file(
                    &path,
                    chunker_registry::default_descriptor(),
                    &digest,
                    manifest.chunk_digest_sha3_256,
                    Some("manifest.norito"),
                )
                .is_err(),
                "approval must reject altered {field}"
            );
        }
    }
    #[test]
    fn manifest_signatures_reader_bounds_json_before_parsing() {
        let file = NamedTempFile::new().unwrap();
        fs::write(file.path(), vec![b' '; MAX_COUNCIL_ENVELOPE_BYTES + 1]).unwrap();
        assert!(
            verify_manifest_signatures_file(
                file.path(),
                chunker_registry::default_descriptor(),
                &Hash::from_bytes([0x33; 32]),
                [0x44; 32],
                Some("manifest.norito"),
            )
            .unwrap_err()
            .contains("exceeds the 1 MiB approval limit")
        );
    }
    #[test]
    fn write_manifest_creates_parent_and_writes_all_bytes() {
        let (_temp, temp_path) = canonical_tempdir();
        let output_path = temp_path.join("nested").join("manifest.to");
        write_manifest(&output_path, b"sorafs-manifest").expect("write manifest");
        assert_eq!(
            fs::read(&output_path).expect("read manifest"),
            b"sorafs-manifest"
        );
    }
    #[cfg(unix)]
    #[test]
    fn write_json_rejects_symlink_output() {
        let (_temp, temp_path) = canonical_tempdir();
        let target_path = temp_path.join("target.json");
        fs::write(&target_path, b"unchanged\n").expect("write target");
        let output_path = temp_path.join("report.json");
        std::os::unix::fs::symlink(&target_path, &output_path).expect("create symlink");
        let err = write_json(&output_path, "changed\n").expect_err("reject symlink output");
        assert!(
            err.contains("must not be a symlink"),
            "unexpected error: {err}"
        );
        assert_eq!(fs::read(&target_path).expect("read target"), b"unchanged\n");
    }
    #[cfg(unix)]
    #[test]
    fn write_binary_rejects_symlink_parent() {
        let (_temp, temp_path) = canonical_tempdir();
        let real_dir = temp_path.join("real");
        fs::create_dir(&real_dir).expect("create real dir");
        let linked_dir = temp_path.join("linked");
        std::os::unix::fs::symlink(&real_dir, &linked_dir).expect("create symlink");
        let output_path = linked_dir.join("envelope.to");
        let err = write_binary(&output_path, b"changed").expect_err("reject symlink parent");
        assert!(
            err.contains("parent") && err.contains("must not be a symlink"),
            "unexpected error: {err}"
        );
        assert!(
            !real_dir.join("envelope.to").exists(),
            "symlink parent should not receive output"
        );
    }
}
