//! Prepare and collect detached author approvals for Taira's mapped trigger manifests.
//! Offline and keyless. This checks only an independently pinned, single-author request
//! set. The native importer must separately rebuild every row from the signed source.
use std::{collections::BTreeMap, path::Path, process::ExitCode};

use iroha_crypto::{PublicKey, Signature};
use iroha_data_model::{
    account::address::ChainDiscriminantGuard,
    smart_contract::manifest::{ContractManifestSignaturePayload, ManifestProvenance},
};
use iroha_fs::PrivateDirectory;
use norito::{
    derive::{JsonDeserialize, JsonSerialize},
    json,
};
use sha2::{Digest, Sha256};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const REQUESTS: &str = "manifest-requests.json";
const RESPONSES: &str = "manifest-approvals.json";
const LIMIT: usize = 64 << 20;
const USAGE: &str = "usage: taira-review-manifests prepare REQUEST_DIR REQUEST_SHA256 NEW_DIR | collect REQUEST_DIR REQUEST_SHA256 SIGNATURE_DIR NEW_DIR";

// An independent decoder of the native-state --prepare-manifests envelope.
#[derive(JsonDeserialize, JsonSerialize)]
struct Request {
    original_signer: PublicKey,
    payload_hex: String,
    payload: ContractManifestSignaturePayload,
}

struct Frames {
    signer: PublicKey,
    bodies: BTreeMap<String, Vec<u8>>,
}

fn review(dir: &Path, expected: &str) -> Result<Frames> {
    let source = PrivateDirectory::open(dir)?;
    let bytes = source.read(REQUESTS, LIMIT)?;
    if hex::encode(Sha256::digest(&*bytes)) != expected {
        return Err("request digest differs".into());
    }
    let _network = ChainDiscriminantGuard::enter(369);
    let requests: BTreeMap<String, Request> =
        json::from_str(std::str::from_utf8(&bytes)?).map_err(|_| "invalid request")?;
    if !(1..=128).contains(&requests.len())
        || json::to_json_bounded(&requests, LIMIT)?.as_bytes() != bytes.as_slice()
    {
        return Err("noncanonical request set or unsupported size".into());
    }
    let signer = requests
        .first_key_value()
        .ok_or("empty request")?
        .1
        .original_signer
        .clone();
    let mut bodies = BTreeMap::new();
    for (id, request) in requests {
        if id.len() != 64
            || !id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || signer != request.original_signer
            || request.payload.code_hash.is_none()
            || request.payload.abi_hash
                != Some(iroha_crypto::Hash::prehashed(
                    iroha_adoption_import::TAIRA_DRAFT_HOST_ABI,
                ))
            || !request
                .payload
                .entrypoints
                .iter()
                .flatten()
                .any(|e| !e.triggers.is_empty())
        {
            return Err("expected single-author trigger manifests with source row digests".into());
        }
        let frame = norito::encode_canonical(&request.payload)?;
        if hex::encode(&frame) != request.payload_hex {
            return Err("displayed payload and signing frame differ".into());
        }
        bodies.insert(id, frame);
    }
    source.revalidate()?;
    Ok(Frames { signer, bodies })
}

fn collect(frames: &Frames, path: &Path) -> Result<String> {
    let signatures = PrivateDirectory::open(path)?;
    if signatures.entries(frames.bodies.len() + 1)?.len() != frames.bodies.len() {
        return Err("signature count differs".into());
    }
    let mut approvals = BTreeMap::new();
    for (id, body) in &frames.bodies {
        let bytes = signatures.read(format!("{id}.sig"), 64 << 10)?;
        let signature = Signature::try_from_bytes(&bytes)?;
        signature.verify(&frames.signer, body)?;
        approvals.insert(
            id.clone(),
            ManifestProvenance {
                signer: frames.signer.clone(),
                signature,
            },
        );
    }
    signatures.revalidate()?;
    Ok(json::to_json_bounded(&approvals, LIMIT)?)
}

fn publish(path: &Path, files: &[(&str, &[u8])]) -> Result<()> {
    let parent = PrivateDirectory::open(path.parent().ok_or("missing parent")?)?;
    let child =
        parent.publish_private_child(path.file_name().ok_or("missing output name")?, files)?;
    let opened = PrivateDirectory::open(path)?;
    if opened.identity()? != child.identity()?
        || opened.entries(files.len() + 1)?.len() != files.len()
    {
        return Err("published directory changed".into());
    }
    for (name, bytes) in files {
        if opened.read(name, bytes.len())?.as_slice() != *bytes {
            return Err("published bytes changed".into());
        }
    }
    opened.revalidate()?;
    parent.revalidate()?;
    Ok(())
}

fn run(args: &[String]) -> Result<()> {
    let [action, directory, digest, rest @ ..] = args else {
        return Err(USAGE.into());
    };
    match (action.as_str(), rest) {
        ("prepare", [output]) => {
            let frames = review(Path::new(directory), digest)?;
            let names: Vec<_> = frames
                .bodies
                .keys()
                .map(|id| format!("{id}.norito"))
                .collect();
            let files: Vec<_> = names
                .iter()
                .zip(frames.bodies.values())
                .map(|(name, body)| (name.as_str(), body.as_slice()))
                .collect();
            publish(Path::new(output), &files)?;
            println!("frames={} signed=false", files.len());
        }
        ("collect", [signatures, output]) => {
            let frames = review(Path::new(directory), digest)?;
            let json = collect(&frames, Path::new(signatures))?;
            publish(Path::new(output), &[(RESPONSES, json.as_bytes())])?;
            println!(
                "verified_signatures={} source_recheck_required=true",
                frames.bodies.len()
            );
        }
        _ => return Err(USAGE.into()),
    }
    Ok(())
}

fn main() -> ExitCode {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if args.is_empty() || args == ["--help"] {
        eprintln!("{USAGE}");
        return if args.is_empty() {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        };
    }
    if run(&args).is_err() {
        // Paths, payloads, signatures and parser diagnostics must stay private.
        eprintln!(
            "Refused manifest operation. Check the pinned request, author, signatures and private directories.\n{USAGE}"
        );
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, Hash, KeyPair};
    use iroha_data_model::{
        events::{
            EventFilterBox,
            time::{ExecutionTime, TimeEventFilter},
        },
        smart_contract::manifest::{
            EntryPointKind, EntrypointAuthorizationV1, EntrypointDescriptor, TriggerCallback,
            TriggerDescriptor,
        },
        trigger::action::Repeats,
    };
    use std::{fs, path::PathBuf};

    fn request(author: &KeyPair, n: u8) -> Request {
        let trigger = TriggerDescriptor {
            id: "wake".parse().unwrap(),
            repeats: Repeats::Exactly(1),
            filter: EventFilterBox::Time(TimeEventFilter::new(ExecutionTime::PreCommit)),
            authority: None,
            metadata: Default::default(),
            callback: TriggerCallback {
                namespace: None,
                entrypoint: "run".into(),
            },
        };
        let entry = EntrypointDescriptor {
            name: "run".into(),
            kind: EntryPointKind::Kotoage,
            params: vec![],
            argument_schema: None,
            return_type: None,
            return_schema: None,
            authorization: EntrypointAuthorizationV1::Anyone,
            read_keys: vec![],
            write_keys: vec![],
            access_hints_complete: None,
            access_hints_skipped: vec![],
            triggers: vec![trigger],
        };
        let payload = ContractManifestSignaturePayload {
            seiyaku_name: None,
            code_hash: Some(Hash::new([n])),
            abi_hash: Some(Hash::prehashed(iroha_adoption_import::TAIRA_DRAFT_HOST_ABI)),
            compiler_fingerprint: None,
            features_bitmap: None,
            access_set_hints: None,
            permissions: vec![],
            events: vec![],
            entrypoints: Some(vec![entry]),
            states: None,
            error_types: None,
            enum_types: vec![],
            error_messages: None,
            kotoba: None,
        };
        Request {
            original_signer: author.public_key().clone(),
            payload_hex: hex::encode(norito::encode_canonical(&payload).unwrap()),
            payload,
        }
    }

    fn fixture() -> (
        tempfile::TempDir,
        PathBuf,
        KeyPair,
        BTreeMap<String, Request>,
    ) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let author = KeyPair::from_seed(vec![12; 32], Algorithm::Ed25519);
        let requests = (1..=3)
            .map(|n| (format!("{n:064x}"), request(&author, n)))
            .collect();
        (temp, root, author, requests)
    }

    fn stage(dir: &Path, rows: &BTreeMap<String, Request>) -> String {
        let raw = json::to_json(rows).unwrap();
        publish(dir, &[(REQUESTS, raw.as_bytes())]).unwrap();
        hex::encode(Sha256::digest(raw.as_bytes()))
    }

    #[test]
    fn three_exact_frames_and_raw_signatures_round_trip_without_replacement() {
        let (_tmp, root, key, rows) = fixture();
        let dir = root.join("request");
        let digest = stage(&dir, &rows);
        let path = |s: &str| root.join(s).to_str().unwrap().to_owned();
        let prepare = [
            "prepare".into(),
            path("request"),
            digest.clone(),
            path("frames"),
        ];
        run(&prepare).unwrap();
        assert!(run(&prepare).is_err());
        let sigs: Vec<_> = rows
            .iter()
            .map(|(id, r)| {
                let body = fs::read(root.join(format!("frames/{id}.norito"))).unwrap();
                assert_eq!(hex::encode(&body), r.payload_hex);
                (
                    format!("{id}.sig"),
                    Signature::new(key.private_key(), &body),
                )
            })
            .collect();
        let files: Vec<_> = sigs
            .iter()
            .map(|(name, sig)| (name.as_str(), sig.payload()))
            .collect();
        publish(&root.join("signatures"), &files).unwrap();
        let args = [
            "collect".into(),
            path("request"),
            digest,
            path("signatures"),
            path("answers"),
        ];
        run(&args).unwrap();
        assert!(run(&args).is_err());
        let raw = fs::read_to_string(root.join("answers").join(RESPONSES)).unwrap();
        let approvals: BTreeMap<String, ManifestProvenance> = json::from_str(&raw).unwrap();
        assert_eq!(json::to_json(&approvals).unwrap(), raw);
        assert_eq!(approvals.len(), 3);
        for (id, a) in approvals {
            assert_eq!(a.signer, *key.public_key());
            a.signature
                .verify(
                    key.public_key(),
                    &hex::decode(&rows[&id].payload_hex).unwrap(),
                )
                .unwrap();
        }
    }

    #[test]
    fn pinned_review_rejects_payload_substitution_and_author_changes() {
        let (_tmp, root, _, mut rows) = fixture();
        let original = stage(&root.join("original"), &rows);
        assert!(review(&root.join("original"), &"0".repeat(64)).is_err());
        let row = rows.first_key_value().unwrap().0.clone();
        rows.get_mut(&row).unwrap().payload.compiler_fingerprint = Some("different".into());
        let edited = stage(&root.join("edited"), &rows);
        assert!(review(&root.join("edited"), &original).is_err());
        assert!(review(&root.join("edited"), &edited).is_err());
        let unsigned = rows.get_mut(&row).unwrap();
        unsigned.payload.abi_hash = None;
        unsigned.payload_hex = hex::encode(norito::encode_canonical(&unsigned.payload).unwrap());
        let missing_abi = stage(&root.join("missing-abi"), &rows);
        assert!(review(&root.join("missing-abi"), &missing_abi).is_err());
        let historical = rows.get_mut(&row).unwrap();
        historical.payload.abi_hash = Some(Hash::new(b"retired host"));
        historical.payload_hex =
            hex::encode(norito::encode_canonical(&historical.payload).unwrap());
        let retired = stage(&root.join("retired"), &rows);
        assert!(review(&root.join("retired"), &retired).is_err());
        let other = KeyPair::from_seed(vec![13; 32], Algorithm::Ed25519);
        rows.insert(row, request(&other, 1));
        let mixed = stage(&root.join("mixed"), &rows);
        assert!(review(&root.join("mixed"), &mixed).is_err());
    }

    #[test]
    fn bad_signature_extra_or_missing_files_cannot_publish_approvals() {
        let (_tmp, root, key, rows) = fixture();
        let digest = stage(&root.join("request"), &rows);
        let reviewed = review(&root.join("request"), &digest).unwrap();
        let other = KeyPair::from_seed(vec![13; 32], Algorithm::Ed25519);
        let signed: Vec<_> = reviewed
            .bodies
            .iter()
            .map(|(id, body)| (format!("{id}.sig"), Signature::new(key.private_key(), body)))
            .collect();
        let mut files: Vec<_> = signed
            .iter()
            .map(|(n, s)| (n.as_str(), s.payload()))
            .collect();
        let wrong = Signature::new(
            other.private_key(),
            reviewed.bodies.first_key_value().unwrap().1,
        );
        let refuse = |name: &str, files: &[(&str, &[u8])]| {
            let sigs = root.join(name);
            publish(&sigs, files).unwrap();
            let path = |p: PathBuf| p.to_str().unwrap().to_owned();
            assert!(
                run(&[
                    "collect".into(),
                    path(root.join("request")),
                    digest.clone(),
                    path(sigs),
                    path(root.join("out"))
                ])
                .is_err()
            );
            assert!(!root.join("out").exists());
        };
        refuse("missing", &files[..2]);
        files.push(("extra.sig", wrong.payload()));
        refuse("extra", &files);
        files.pop();
        files[0].1 = files[1].1;
        refuse("replayed", &files);
        files[0].1 = wrong.payload();
        refuse("wrong-key", &files);
    }
}
