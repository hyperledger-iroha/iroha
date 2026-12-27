//! Developer helper for regenerating the vote tally Halo2 bundle artifacts.
#![allow(unexpected_cfgs)]

#[cfg(not(all(
    feature = "dev-tests",
    feature = "halo2-dev-tests",
    feature = "zk-halo2-ipa"
)))]
fn main() {
    eprintln!("Enable `dev-tests`, `halo2-dev-tests` and `zk-halo2-ipa` to build this example.");
}

#[cfg(all(
    feature = "dev-tests",
    feature = "halo2-dev-tests",
    feature = "zk-halo2-ipa"
))]
fn main() -> eyre::Result<()> {
    vote_tally_bundle::run()
}

#[cfg(all(
    feature = "dev-tests",
    feature = "halo2-dev-tests",
    feature = "zk-halo2-ipa"
))]
#[path = "../tests/zk_testkit.rs"]
mod zk_testkit;

#[cfg(all(
    feature = "dev-tests",
    feature = "halo2-dev-tests",
    feature = "zk-halo2-ipa"
))]
mod vote_tally_bundle {
    use std::{env, fs, path::PathBuf};

    use eyre::{Result, WrapErr};
    use iroha_data_model::zk::OpenVerifyEnvelope;
    use norito::json::{self, Value};

    pub fn run() -> Result<()> {
        let out_dir = env::args()
            .nth(1)
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("artifacts/zk_vote_tally"));
        fs::create_dir_all(&out_dir)
            .wrap_err_with(|| format!("failed to create {}", out_dir.display()))?;

        let bundle = generate_bundle()?;

        let vk_path = out_dir.join("vote_tally_vk.zk1");
        fs::write(&vk_path, &bundle.vk_bytes)
            .wrap_err_with(|| format!("failed to write {}", vk_path.display()))?;

        let proof_path = out_dir.join("vote_tally_proof.zk1");
        fs::write(&proof_path, &bundle.proof_bytes)
            .wrap_err_with(|| format!("failed to write {}", proof_path.display()))?;

        let elapsed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
        let generated_unix_ms = u64::try_from(elapsed.as_millis())?;
        let meta = norito::json!({
            "generated_unix_ms": (generated_unix_ms),
            "bundle": (vote_tally::summary_to_json(&bundle.summary)),
        });
        let meta_path = out_dir.join("vote_tally_meta.json");
        fs::write(&meta_path, json::to_vec_pretty(&meta)?)
            .wrap_err_with(|| format!("failed to write {}", meta_path.display()))?;

        let summary_json = vote_tally::summary_to_json(&bundle.summary);
        println!("wrote vote tally bundle artifacts to {}", out_dir.display());
        println!(
            "bundle summary:\n{}",
            json::to_string_pretty(&summary_json)?
        );
        Ok(())
    }

    struct VoteTallyArtifacts {
        summary: vote_tally::BundleSummary,
        vk_bytes: Vec<u8>,
        proof_bytes: Vec<u8>,
    }

    fn generate_bundle() -> Result<VoteTallyArtifacts> {
        // The shared fixture verifies the proof before returning its Norito envelope.
        // The two artifact files contain the inner ZK1 payloads.
        let bundle = super::zk_testkit::vote_merkle8_bundle();
        let envelope: OpenVerifyEnvelope = norito::decode_from_bytes(&bundle.proof_bytes)?;
        let vk = bundle
            .vk_record
            .key
            .as_ref()
            .ok_or_else(|| eyre::eyre!("missing inline vote tally verifying key"))?;
        let vk_bytes = vk.bytes.clone();
        let proof_bytes = envelope.proof_bytes;
        let summary = vote_tally::BundleSummary {
            backend: envelope.circuit_id,
            circuit_id: bundle.circuit_id.to_owned(),
            commit_hex: hex::encode(bundle.commit_bytes()),
            root_hex: hex::encode(bundle.root_bytes()),
            schema_hash_hex: hex::encode(bundle.vk_record.public_inputs_schema_hash),
            vk_commit_hex: hex::encode(envelope.vk_hash),
            vk_len: vk_bytes.len(),
            proof_len: proof_bytes.len(),
        };

        Ok(VoteTallyArtifacts {
            summary,
            vk_bytes,
            proof_bytes,
        })
    }

    #[test]
    fn generated_bundle_contains_zk1_payloads() {
        let artifacts = generate_bundle().expect("generate a verified vote tally proof");
        assert!(artifacts.vk_bytes.starts_with(b"ZK1\0"));
        assert!(artifacts.proof_bytes.starts_with(b"ZK1\0"));
        assert_eq!(artifacts.summary.vk_len, artifacts.vk_bytes.len());
        assert_eq!(artifacts.summary.proof_len, artifacts.proof_bytes.len());
        assert_eq!(
            artifacts.summary.backend,
            "halo2/pasta/ipa/vote-bool-commit-merkle8"
        );
        assert_eq!(
            artifacts.summary.circuit_id,
            "halo2/pasta/vote-bool-commit-merkle8"
        );
    }

    mod vote_tally {
        use super::*;

        #[derive(Debug, Clone)]
        pub struct BundleSummary {
            pub backend: String,
            pub circuit_id: String,
            pub commit_hex: String,
            pub root_hex: String,
            pub schema_hash_hex: String,
            pub vk_commit_hex: String,
            pub vk_len: usize,
            pub proof_len: usize,
        }

        pub fn summary_to_json(summary: &BundleSummary) -> Value {
            norito::json!({
                "backend": (summary.backend),
                "circuit_id": (summary.circuit_id),
                "commit_hex": (summary.commit_hex),
                "root_hex": (summary.root_hex),
                "schema_hash_hex": (summary.schema_hash_hex),
                "vk_commit_hex": (summary.vk_commit_hex),
                "vk_len": (summary.vk_len),
                "proof_len": (summary.proof_len),
            })
        }

        #[cfg(test)]
        mod tests {
            use super::*;

            #[test]
            fn summary_to_json_emits_expected_structure() {
                let backend = "backend-x".to_owned();
                let circuit_id = "circuit-y".to_owned();
                let commit_hex = "deadbeef".to_owned();
                let root_hex = "aabbccdd".to_owned();
                let schema_hash_hex = "11223344".to_owned();
                let vk_commit_hex = "55667788".to_owned();
                let vk_len = 1024usize;
                let proof_len = 2048usize;

                let summary = BundleSummary {
                    backend: backend.clone(),
                    circuit_id: circuit_id.clone(),
                    commit_hex: commit_hex.clone(),
                    root_hex: root_hex.clone(),
                    schema_hash_hex: schema_hash_hex.clone(),
                    vk_commit_hex: vk_commit_hex.clone(),
                    vk_len,
                    proof_len,
                };

                let value = summary_to_json(&summary);
                let object = value
                    .as_object()
                    .expect("vote tally summary should serialize as JSON object");

                assert_eq!(
                    object.get("backend").and_then(Value::as_str),
                    Some(backend.as_str())
                );
                assert_eq!(
                    object.get("circuit_id").and_then(Value::as_str),
                    Some(circuit_id.as_str())
                );
                assert_eq!(
                    object.get("commit_hex").and_then(Value::as_str),
                    Some(commit_hex.as_str())
                );
                assert_eq!(
                    object.get("root_hex").and_then(Value::as_str),
                    Some(root_hex.as_str())
                );
                assert_eq!(
                    object.get("schema_hash_hex").and_then(Value::as_str),
                    Some(schema_hash_hex.as_str())
                );
                assert_eq!(
                    object.get("vk_commit_hex").and_then(Value::as_str),
                    Some(vk_commit_hex.as_str())
                );
                assert_eq!(
                    object.get("vk_len").and_then(Value::as_u64),
                    Some(vk_len as u64)
                );
                assert_eq!(
                    object.get("proof_len").and_then(Value::as_u64),
                    Some(proof_len as u64)
                );
                assert_eq!(object.len(), 8, "unexpected additional vote summary fields");
            }
        }
    }
}
