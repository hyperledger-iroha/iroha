//! Authenticate a complete native fee accounting window against independent checkpoints.
//! Inputs are canonical Norito artifacts with exact SHA-256 pins. The returned
//! projection contains only finality-authenticated native records; application
//! signatures, provider legal independence and capacity assumptions remain external.
use iroha_data_model::{
    account::AccountId,
    fee_evidence::{
        FeeEvidencePayloadV1, FeeEvidenceRecordV1, FeeEvidenceTrustAnchorV1,
        FeeEvidenceWindowProofV1,
    },
    validation_fee::ValidationFeePolicyRegistryV1,
};
use norito::JsonSerialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    fs::{self, File},
    io::Read,
    path::Path,
    process,
};
const STAKING_CLAIMS_CHECK: &str = "staking_validator_and_two_nominator_claims";
const MAX_PROOF_BYTES: u64 = 128 * 1024 * 1024;
const MAX_ANCHOR_BYTES: u64 =
    iroha_data_model::sumeragi_finality::MAX_FINALITY_CHECKPOINT_BYTES as u64 + 64 * 1024;
const MAX_CONTRACT_BYTES: u64 = 16 * 1024 * 1024;
#[derive(JsonSerialize)]
struct BlockProjection {
    height: String,
    block_hash: String,
    timestamp_ms: String,
    registry: Option<ValidationFeePolicyRegistryV1>,
    records: Vec<FeeEvidenceRecordV1>,
}
#[derive(JsonSerialize)]
struct Projection {
    version: u16,
    network_id: String,
    blocks: Vec<BlockProjection>,
}
#[derive(JsonSerialize)]
struct Verified {
    schema: String,
    proof_sha256: String,
    trust_anchor_sha256: String,
    network_id: String,
    checks: BTreeMap<String, bool>,
    authenticated_projection: Projection,
}
#[derive(JsonSerialize)]
struct VerifiedContractArtifact {
    sha256: String,
    code_hash_hex: String,
}
#[derive(JsonSerialize)]
struct VerifiedWithContracts {
    schema: String,
    closing_context_id_hex: String,
    registry_snapshot_hash_hex: String,
    proof_sha256: String,
    trust_anchor_sha256: String,
    network_id: String,
    checks: BTreeMap<String, bool>,
    authenticated_projection: Projection,
    verified_contract_artifacts: BTreeMap<String, VerifiedContractArtifact>,
}
fn verify_contract_bytes(bytes: &[u8], expected_code_hash: &[u8; 32]) -> Result<(), String> {
    // The evidence must bind the ordinary ABI V1 interface.
    let authenticated_evidence =
        ivm::verify_contract_artifact_for_policy(bytes, ivm::SyscallPolicy::AbiV1).map_err(
            |error| format!("contract artifact is not deployable by this native runtime: {error}"),
        )?;
    if authenticated_evidence.code_hash.as_ref() != expected_code_hash {
        return Err(
            "signed contract artifact differs from the finalized governed code hash".into(),
        );
    }
    Ok(())
}
fn read_pinned(path: &str, expected: &str, max: u64) -> Result<Vec<u8>, String> {
    let path = Path::new(path);
    if !path.is_absolute()
        || expected.len() != 64
        || !expected
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("absolute input paths and lowercase SHA-256 pins are required".into());
    }
    let before = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !before.is_file() || before.len() > max {
        return Err("input is not a bounded regular file".into());
    }
    #[cfg(unix)]
    let mut file = {
        use rustix::fs::{Mode, OFlags, open, openat};
        let mut directory = open(
            "/",
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW,
            Mode::empty(),
        )
        .map_err(|e| e.to_string())?;
        let components = path.components().skip(1).collect::<Vec<_>>();
        let (last, parents) = components.split_last().ok_or("missing artifact filename")?;
        for component in parents {
            let std::path::Component::Normal(name) = component else {
                return Err("input paths must not contain parent traversal".into());
            };
            directory = openat(
                &directory,
                *name,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW,
                Mode::empty(),
            )
            .map_err(|e| format!("input parent must not be a symbolic link: {e}"))?;
        }
        let std::path::Component::Normal(name) = last else {
            return Err("input must have a regular filename".into());
        };
        File::from(
            openat(
                &directory,
                *name,
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK,
                Mode::empty(),
            )
            .map_err(|e| e.to_string())?,
        )
    };
    #[cfg(not(unix))]
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let opened = file.metadata().map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if before.dev() != opened.dev() || before.ino() != opened.ino() {
            return Err("input file identity changed during opening".into());
        }
    }
    let mut bytes = Vec::new();
    file.by_ref()
        .take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    let after = file.metadata().map_err(|e| e.to_string())?;
    if !after.is_file()
        || after.len() != opened.len()
        || after.modified().ok() != opened.modified().ok()
    {
        return Err("input file changed during reading".into());
    }
    if bytes.len() as u64 > max || hex::encode(Sha256::digest(&bytes)) != expected {
        return Err("input artifact SHA-256 mismatch".into());
    }
    Ok(bytes)
}
/// Require a witnessed conversion followed by full claims for one validator and
/// two of its nominators. Call only on the native verifier's authenticated window.
/// The opening checkpoint establishes balances. It cannot witness new funding.
fn require_staking_claims(blocks: &[BlockProjection]) -> Result<(), String> {
    type Group<'a> = (u64, &'a AccountId);
    #[derive(Default)]
    struct Credit<'a> {
        amount: u128,
        roles: BTreeSet<(Group<'a>, bool)>,
    }
    #[derive(Default)]
    struct Paid<'a> {
        validator: Option<&'a AccountId>,
        nominators: BTreeSet<&'a AccountId>,
    }
    // Each entry is backed by a record or share in the bounded proof.
    let mut converted = BTreeSet::new();
    let mut pending = BTreeMap::<&AccountId, Credit>::new();
    let mut paid = BTreeMap::<Group, Paid>::new();
    for block in blocks.iter().skip(1) {
        // Core accrues an older allocation's exposure page before transactions.
        // The current block's scheduled conversion follows them. Record key
        // order alone cannot recover either of these execution boundaries.
        for record in &block.records {
            let FeeEvidencePayloadV1::RewardEntitlement(page) = &record.payload else {
                continue;
            };
            for (historical, amount) in &page.shares {
                if *amount == 0 {
                    continue;
                }
                let beneficiary = page
                    .beneficiaries
                    .get(historical)
                    .ok_or("missing historical reward beneficiary")?;
                let credit = pending.entry(beneficiary).or_default();
                credit.amount = credit
                    .amount
                    .checked_add(*amount)
                    .ok_or("staking claim credit overflow")?;
                if converted.contains(&page.allocation_sequence) {
                    let group = (page.allocation_sequence, &page.validator);
                    credit.roles.insert((group, historical == &page.validator));
                }
            }
        }
        for record in &block.records {
            let FeeEvidencePayloadV1::RewardClaim(claim) = &record.payload else {
                continue;
            };
            // Recovery changes the payee, never the original beneficiary. A
            // native claim drains all credits, including unrelated allocations.
            // Window verification charges any excess to the opening reserve.
            let Some(credit) = pending.remove(&claim.beneficiary_id) else {
                continue;
            };
            if claim.xor_minor < credit.amount {
                return Err("claim does not cover the beneficiary's full accrued credit".into());
            }
            for (group, is_validator) in credit.roles {
                let recipients = paid.entry(group).or_default();
                if is_validator {
                    recipients.validator = Some(&claim.beneficiary_id);
                } else {
                    recipients.nominators.insert(&claim.beneficiary_id);
                }
            }
        }
        for record in &block.records {
            if let FeeEvidencePayloadV1::RewardAllocation(allocation) = &record.payload {
                converted.insert(allocation.sequence);
            }
        }
    }
    if paid.into_values().any(|mut group| {
        group.validator.is_some_and(|validator| {
            group.nominators.remove(validator);
            group.nominators.len() >= 2
        })
    }) {
        Ok(())
    } else {
        Err("missing funded claims by one validator and two distinct nominators from the same conversion".into())
    }
}

fn run(arguments: impl IntoIterator<Item = String>) -> Result<String, String> {
    let mut arguments = arguments.into_iter();
    let mut options = BTreeMap::new();
    let mut staking_claims = false;
    while let Some(key) = arguments.next() {
        if key == "--help" {
            return Ok(
                "validation_fee_rewards_evidence_verify --proof ABS.nrt --proof-sha256 HEX --trust-anchor ABS.nrt --trust-anchor-sha256 HEX --network-id GENESIS_HASH\nOptional --require-staking-claims requires one new conversion with paid claims by a validator and two distinct nominators of that validator.\nOptional release binding requires all four --pool-artifact ABS.to --pool-sha256 HEX --wrapper-artifact ABS.to --wrapper-sha256 HEX flags. These artifacts must match the finalized closing conversion policy.\nBoth proof artifacts use canonical native Norito. Obtain the opening and closing checkpoints independently. Never derive trust inputs from the unverified proof.".into()
            );
        }
        if key == "--require-staking-claims" {
            if staking_claims {
                return Err("duplicate --require-staking-claims".into());
            }
            staking_claims = true;
            continue;
        }
        if ![
            "--proof",
            "--proof-sha256",
            "--trust-anchor",
            "--trust-anchor-sha256",
            "--network-id",
            "--pool-artifact",
            "--pool-sha256",
            "--wrapper-artifact",
            "--wrapper-sha256",
        ]
        .contains(&key.as_str())
            || options
                .insert(key, arguments.next().ok_or("missing argument value")?)
                .is_some()
        {
            return Err("unknown or duplicate verifier argument".into());
        }
    }
    let value = |name: &str| {
        options
            .get(name)
            .map(String::as_str)
            .ok_or_else(|| format!("missing {name}"))
    };
    let proof_pin = value("--proof-sha256")?;
    let anchor_pin = value("--trust-anchor-sha256")?;
    let proof_bytes = read_pinned(value("--proof")?, proof_pin, MAX_PROOF_BYTES)?;
    let anchor_bytes = read_pinned(value("--trust-anchor")?, anchor_pin, MAX_ANCHOR_BYTES)?;
    let anchor: FeeEvidenceTrustAnchorV1 = norito::decode_canonical(&anchor_bytes)
        .map_err(|e| format!("noncanonical independent trust anchor: {e}"))?;
    let network = hex::encode(anchor.network_id.as_bytes());
    if value("--network-id")? != network {
        return Err("independent checkpoint network differs from expected network".into());
    }
    let proof: FeeEvidenceWindowProofV1 = norito::decode_canonical(&proof_bytes)
        .map_err(|e| format!("noncanonical native fee proof: {e}"))?;
    proof.verify(&anchor)?;
    let contract_options = [
        "--pool-artifact",
        "--pool-sha256",
        "--wrapper-artifact",
        "--wrapper-sha256",
    ];
    let verify_contracts = contract_options
        .iter()
        .any(|key| options.contains_key(*key));
    let mut closing_context_id_hex = String::new();
    let mut registry_snapshot_hash_hex = String::new();
    let verified_contract_artifacts = if verify_contracts {
        let closing = proof
            .blocks
            .last()
            .ok_or("verified window has no closing block")?;
        let checkpoint = &anchor.opening_checkpoint;
        let mut verifier =
            iroha_data_model::sumeragi_finality::SumeragiFinalityVerifier::from_trusted_checkpoint(
                checkpoint,
                &anchor.network_id,
                checkpoint.chain_id(),
            )
            .map_err(|error| error.to_string())?;
        for (index, block) in proof.blocks.iter().enumerate() {
            let authenticated_evidence = if index == 0 {
                verifier.verify_same_decision(checkpoint.tip(), &block.finality)
            } else {
                verifier.verify(&block.finality)
            }
            .map_err(|error| error.to_string())?;
            closing_context_id_hex = hex::encode(authenticated_evidence.context_id().as_ref());
        }
        registry_snapshot_hash_hex = hex::encode(
            closing
                .registry
                .as_ref()
                .ok_or("closing conversion registry is absent")?
                .snapshot_hash()
                .map_err(|e| e.to_string())?,
        );
        let binding = &closing
            .registry
            .as_ref()
            .ok_or("closing conversion registry is absent")?
            .payout_policies
            .effective_entry_at_height(closing.finality.height())
            .ok_or("closing conversion policy is not finalized")?
            .payout_binding;
        let mut artifacts = BTreeMap::new();
        for (role, path_key, sha_key, expected) in [
            (
                "soraswap_pool",
                "--pool-artifact",
                "--pool-sha256",
                &binding.pool_code_hash,
            ),
            (
                "soraswap_wrapper",
                "--wrapper-artifact",
                "--wrapper-sha256",
                &binding.code_hash,
            ),
        ] {
            let sha256 = value(sha_key)?;
            let bytes = read_pinned(value(path_key)?, sha256, MAX_CONTRACT_BYTES)?;
            verify_contract_bytes(&bytes, expected)?;
            artifacts.insert(
                role.to_owned(),
                VerifiedContractArtifact {
                    sha256: sha256.to_owned(),
                    code_hash_hex: hex::encode(expected),
                },
            );
        }
        Some(artifacts)
    } else {
        None
    };
    let projection = Projection {
        version: 1,
        network_id: network.clone(),
        blocks: proof
            .blocks
            .into_iter()
            .map(|b| BlockProjection {
                height: b.finality.height().to_string(),
                block_hash: hex::encode(b.finality.block_header.hash().as_ref()),
                timestamp_ms: b.header().creation_time().as_millis().to_string(),
                registry: b.registry,
                records: b.evidence.records,
            })
            .collect(),
    };
    let mut checks: BTreeMap<String, bool> = [
        "native_canonical_decoding",
        "network_and_checkpoint",
        "parliament_enactments",
        "receipt_inclusion",
        "conversion_inclusion",
        "original_signed_reference_reports",
        "historical_validator_membership",
        "allocation_inclusion",
        "claim_inclusion",
        "reserved_funding",
        "complete_accounting_window",
    ]
    .into_iter()
    .map(|name| (name.to_owned(), true))
    .collect();
    if staking_claims {
        require_staking_claims(&projection.blocks)?;
        checks.insert(STAKING_CLAIMS_CHECK.into(), true);
    }
    let result = Verified {
        schema: "iroha.validation_fee_rewards.verified.v1".into(),
        proof_sha256: proof_pin.into(),
        trust_anchor_sha256: anchor_pin.into(),
        network_id: network,
        checks,
        authenticated_projection: projection,
    };
    let output = if let Some(verified_contract_artifacts) = verified_contract_artifacts {
        norito::json::to_json(&VerifiedWithContracts {
            schema: "iroha.validation_fee_rewards.release_verified.v1".into(),
            closing_context_id_hex,
            registry_snapshot_hash_hex,
            proof_sha256: result.proof_sha256,
            trust_anchor_sha256: result.trust_anchor_sha256,
            network_id: result.network_id,
            checks: result.checks,
            authenticated_projection: result.authenticated_projection,
            verified_contract_artifacts,
        })
    } else {
        norito::json::to_json(&result)
    }
    .map_err(|e| e.to_string())?;
    if output.len() > 256 * 1024 * 1024 {
        return Err("authenticated projection exceeds its byte bound".into());
    }
    Ok(output)
}
fn main() {
    match run(env::args().skip(1)) {
        Ok(output) => println!("{output}"),
        Err(error) => {
            eprintln!("validation fee native proof: {error}");
            process::exit(1);
        }
    }
}

#[cfg(test)]
#[path = "../../../iroha_data_model/tests/support/automatic_reward_evidence.rs"]
mod fixture;

#[cfg(test)]
mod tests {
    use super::*;
    use fixture::account;

    fn certified_window() -> &'static (FeeEvidenceWindowProofV1, FeeEvidenceTrustAnchorV1) {
        static WINDOW: std::sync::LazyLock<(FeeEvidenceWindowProofV1, FeeEvidenceTrustAnchorV1)> =
            std::sync::LazyLock::new(|| {
                let prefix = fixture::prefix();
                let binding = fixture::binding(&prefix.network_id());
                fixture::prove(prefix, fixture::vectors(&binding))
            });
        &WINDOW
    }

    #[test]
    fn pinned_staking_claims_require_a_complete_authenticated_conversion_window() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let verify =
            |proof: &FeeEvidenceWindowProofV1, anchor: &FeeEvidenceTrustAnchorV1, require: bool| {
                let mut args = vec![
                    "--network-id".into(),
                    hex::encode(anchor.network_id.as_bytes()),
                ];
                for (name, bytes) in [
                    ("proof", norito::encode_canonical(proof).unwrap()),
                    ("trust-anchor", norito::encode_canonical(anchor).unwrap()),
                ] {
                    let file = root.join(name);
                    fs::write(&file, &bytes).unwrap();
                    args.extend([
                        format!("--{name}"),
                        file.to_str().unwrap().to_owned(),
                        format!("--{name}-sha256"),
                        hex::encode(Sha256::digest(&bytes)),
                    ]);
                }
                if require {
                    args.push("--require-staking-claims".into());
                }
                run(args)
            };
        let (proof, anchor) = certified_window();
        let verified = verify(proof, anchor, true).unwrap();
        let value: norito::json::Value = norito::json::from_str(&verified).unwrap();
        assert_eq!(value["checks"][STAKING_CLAIMS_CHECK].as_bool(), Some(true));
        let prefix = fixture::prefix();
        let binding = fixture::binding(&prefix.network_id());
        let (paged, checkpoint) = fixture::prove(prefix, fixture::two_page_vectors(&binding));
        verify(&paged, &checkpoint, true).expect("both archive pages fund all three full claims");
        // A later independently verified checkpoint still authenticates the
        // recovered claim but omits the actual conversion.
        let (suffix, later) = fixture::after_conversion(proof, anchor);
        let ordinary = verify(&suffix, &later, false).unwrap();
        assert!(!ordinary.contains(STAKING_CLAIMS_CHECK));
        assert!(
            verify(&suffix, &later, true)
                .unwrap_err()
                .contains("missing funded claims")
        );
        let mut tampered = proof.clone();
        tampered.blocks[3].evidence.records.clear();
        assert!(
            verify(&tampered, anchor, true).is_err(),
            "repinning bytes cannot replace native finality"
        );
    }

    // Isolate the post-verification predicate for independent counterexamples.
    fn staking_window() -> Vec<BlockProjection> {
        use FeeEvidencePayloadV1::{RewardAllocation, RewardClaim, RewardEntitlement};
        certified_window()
            .0
            .blocks
            .iter()
            .map(|block| BlockProjection {
                height: block.finality.height().to_string(),
                block_hash: String::new(),
                timestamp_ms: String::new(),
                registry: None,
                records: block
                    .evidence
                    .records
                    .iter()
                    .filter(|r| {
                        matches!(
                            r.payload,
                            RewardAllocation(_) | RewardEntitlement(_) | RewardClaim(_)
                        )
                    })
                    .cloned()
                    .collect(),
            })
            .collect()
    }

    #[test]
    fn staking_coverage_requires_new_conversion_and_all_three_paid_beneficiaries() {
        let mut window = staking_window();
        require_staking_claims(&window).unwrap();
        assert!(
            require_staking_claims(&window[1..]).is_err(),
            "opening funding"
        );
        assert!(
            require_staking_claims(&window[..3]).is_err(),
            "unpaid shares"
        );
        for index in 0..3 {
            let removed = window[3].records.remove(index);
            assert!(
                require_staking_claims(&window).is_err(),
                "missing role {index}"
            );
            window[3].records.insert(index, removed);
        }
        let FeeEvidencePayloadV1::RewardAllocation(allocation) =
            window[1].records.remove(0).payload
        else {
            unreachable!()
        };
        window[1].records.push(FeeEvidenceRecordV1 {
            key: "old/allocation".parse().unwrap(),
            recorded_at_height: 17,
            payload: FeeEvidencePayloadV1::RewardAllocationSource(allocation),
        });
        assert!(
            require_staking_claims(&window).is_err(),
            "reattached source"
        );
    }

    #[test]
    fn staking_coverage_respects_native_order_recovery_and_all_outstanding_credits() {
        let mut window = staking_window();
        let page = window[2].records.pop().unwrap();
        // The entitlement executes before claims even if its key sorts later.
        window[3].records.push(page.clone());
        require_staking_claims(&window).unwrap();
        window[3].records.pop();
        window[1].records.push(page.clone());
        assert!(
            require_staking_claims(&window).is_err(),
            "conversion cannot fund its own earlier page"
        );
        window[1].records.pop();
        window[2].records.push(page.clone());
        let mut older = page;
        let FeeEvidencePayloadV1::RewardEntitlement(credit) = &mut older.payload else {
            unreachable!()
        };
        credit.allocation_sequence += 1;
        window[2].records.push(older);
        assert!(
            require_staking_claims(&window).is_err(),
            "claim ignores other credits"
        );
        for record in &mut window[3].records {
            let FeeEvidencePayloadV1::RewardClaim(claim) = &mut record.payload else {
                unreachable!()
            };
            claim.xor_minor *= 2;
        }
        require_staking_claims(&window).unwrap();
    }

    #[test]
    fn staking_coverage_requires_distinct_positive_shares_of_one_validator() {
        use FeeEvidencePayloadV1::{RewardClaim, RewardEntitlement};
        for change in 0..4 {
            let mut window = staking_window();
            let RewardEntitlement(page) = &mut window[2].records[0].payload else {
                unreachable!()
            };
            let mut other = page.clone();
            let amount = page.shares.remove(&account(3)).unwrap();
            page.beneficiaries.remove(&account(3));
            other.shares = BTreeMap::from([(account(3), amount)]);
            other.beneficiaries = BTreeMap::from([(account(3), account(3))]);
            other.page_index += 1;
            match change {
                0 => other.validator = account(4),
                1 => other.allocation_sequence += 1,
                2 => {
                    other.shares.insert(account(3), 0);
                }
                _ => {
                    other.beneficiaries.insert(account(3), account(2));
                    let RewardClaim(bob) = &mut window[3].records[1].payload else {
                        unreachable!()
                    };
                    bob.xor_minor += amount;
                    window[3].records.pop();
                }
            }
            let mut record = window[2].records[0].clone();
            record.payload = RewardEntitlement(other);
            window[2].records.push(record);
            assert!(
                require_staking_claims(&window).is_err(),
                "changed share {change}"
            );
        }
    }

    #[test]
    fn staking_claim_flag_cannot_substitute_for_the_pinned_native_proof() {
        let flag = "--require-staking-claims".to_string();
        assert_eq!(run([flag.clone()]).unwrap_err(), "missing --proof-sha256");
        assert_eq!(
            run([flag.clone(), flag]).unwrap_err(),
            "duplicate --require-staking-claims"
        );
    }

    #[test]
    fn release_contract_bytes_must_match_native_full_artifact_hash() {
        let bytes = kotodama_lang::compiler::Compiler::new()
            .compile_source("seiyaku ReleaseContract { view fn value() authorize(anyone) -> int { return 7; } }")
            .unwrap();
        let expected: [u8; 32] = ivm::contract_code_hash(&bytes).into();
        super::verify_contract_bytes(&bytes, &expected).unwrap();
        assert!(super::verify_contract_bytes(&bytes, &[0x42; 32]).is_err());
        assert!(super::verify_contract_bytes(&bytes[..4], &expected).is_err());

        let parsed =
            ivm::ProgramMetadata::parse_for_policy(&bytes, ivm::SyscallPolicy::AbiV1).unwrap();
        let mut interface = parsed.contract_interface.unwrap();
        let original_section = interface.encode_section();
        let section_end = parsed.header_len + original_section.len();
        assert_eq!(&bytes[parsed.header_len..section_end], &original_section);
        interface.abi_hash[0] ^= 1;
        let changed_section = interface.encode_section();
        assert_eq!(changed_section.len(), original_section.len());
        // Preserve the compiler's debug/literal sections and their absolute
        // offsets. Only the independently checked interface ABI is changed.
        let mut wrong_abi = bytes.clone();
        wrong_abi[parsed.header_len..section_end].copy_from_slice(&changed_section);
        assert!(
            ivm::ProgramMetadata::parse_for_policy(&wrong_abi, ivm::SyscallPolicy::AbiV1).is_ok(),
            "metadata parsing alone cannot authenticate the runtime ABI"
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap().join("wrong-abi.to");
        fs::write(&path, &wrong_abi).unwrap();
        let exact_sha = hex::encode(Sha256::digest(&wrong_abi));
        let checked = read_pinned(path.to_str().unwrap(), &exact_sha, 1024 * 1024).unwrap();
        let exact_code_hash: [u8; 32] = ivm::contract_code_hash(&checked).into();
        let error = super::verify_contract_bytes(&checked, &exact_code_hash).unwrap_err();
        assert!(error.contains("abi_hash"), "unexpected error: {error}");
    }
    #[test]
    fn pinned_input_rejects_changed_bytes_and_symbolic_links() {
        let dir = tempfile::tempdir().unwrap();
        let directory = dir.path().canonicalize().unwrap();
        let path = directory.join("proof.nrt");
        fs::write(&path, b"canonical artifact").unwrap();
        let pin = hex::encode(Sha256::digest(b"canonical artifact"));
        assert_eq!(
            read_pinned(path.to_str().unwrap(), &pin, 100).unwrap(),
            b"canonical artifact"
        );
        fs::write(&path, b"different artifact").unwrap();
        assert!(read_pinned(path.to_str().unwrap(), &pin, 100).is_err());
        #[cfg(unix)]
        {
            let link = directory.join("link.nrt");
            std::os::unix::fs::symlink(&path, &link).unwrap();
            assert!(read_pinned(link.to_str().unwrap(), &pin, 100).is_err());
            let parent_link = directory.join("linked-directory");
            std::os::unix::fs::symlink(&directory, &parent_link).unwrap();
            assert!(
                read_pinned(parent_link.join("proof.nrt").to_str().unwrap(), &pin, 100).is_err()
            );
        }
    }
}
