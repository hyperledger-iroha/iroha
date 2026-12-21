//! Authenticate a complete native fee accounting window against independent checkpoints.
//! Inputs are canonical Norito artifacts with exact SHA-256 pins. The returned
//! projection contains finality-authenticated native records. Signed staking payments,
//! claims and replay can be checked using the same certified blocks. Provider independence
//! and capacity assumptions remain external.
#[path = "validation_fee_rewards_evidence_verify/funding.rs"]
mod funding;
#[path = "validation_fee_rewards_evidence_verify/staking_fees.rs"]
mod staking_fees;

use iroha_core::validation_fee_rewards::claim_evidence::SignedClaims;
use iroha_data_model::{
    account::AccountId,
    fee_evidence::{
        FeeEvidencePayloadV1, FeeEvidenceRecordV1, FeeEvidenceTrustAnchorV1,
        FeeEvidenceWindowProofV1,
    },
    validation_fee::{ValidationFeePolicyRegistryV1, ValidationFeeTreasuryPayoutBindingV1},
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
const STAKING_REPLAY_CHECK: &str = "signed_staking_claims_and_rejected_replay";
const STAKING_FUNDING_CHECK: &str = "staking_conversion_from_enacted_fee_collections";
const STAKING_FEES_CHECK: &str = "signed_staking_bond_with_distinct_paid_validation_fee";
const STAKING_BURNS_CHECK: &str = "staking_claims_and_replay_authority_xor_burns";
const MAX_PROOF_BYTES: u64 =
    iroha_core::query::native_receipts::MAX_FEE_EVIDENCE_WINDOW_BYTES as u64;
const MAX_ANCHOR_BYTES: u64 =
    iroha_core::query::native_receipts::MAX_FEE_EVIDENCE_ANCHOR_BYTES as u64;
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
#[derive(Clone, Copy, PartialEq, Eq)]
struct ConversionCode {
    pool: [u8; 32],
    wrapper: [u8; 32],
}

impl From<&ValidationFeeTreasuryPayoutBindingV1> for ConversionCode {
    fn from(binding: &ValidationFeeTreasuryPayoutBindingV1) -> Self {
        Self {
            pool: binding.pool_code_hash,
            wrapper: binding.code_hash,
        }
    }
}

/// Require a witnessed conversion followed by full claims for one validator and
/// two of its nominators. Call only on the native verifier's authenticated window.
/// The opening checkpoint establishes balances. It cannot witness new funding.
fn require_staking_claims(
    blocks: &[BlockProjection],
    release: Option<ConversionCode>,
    signed: Option<&SignedClaims>,
    funded: Option<&BTreeSet<u64>>,
) -> Result<(), String> {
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
        replayed: bool,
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
            if signed.is_some_and(|claims| !claims.paid(claim.sequence)) {
                continue;
            }
            for (group, is_validator) in credit.roles {
                let recipients = paid.entry(group).or_default();
                recipients.replayed |= signed.is_some_and(|claims| claims.replayed(claim.sequence));
                if is_validator {
                    recipients.validator = Some(&claim.beneficiary_id);
                } else {
                    recipients.nominators.insert(&claim.beneficiary_id);
                }
            }
        }
        for record in &block.records {
            // Policy revisions may change code without changing custody. A
            // closing artifact pin must also cover the funding conversion.
            if let FeeEvidencePayloadV1::RewardAllocation(allocation) = &record.payload
                && funded.is_none_or(|sequences| sequences.contains(&allocation.sequence))
                && release.is_none_or(|code| {
                    block
                        .registry
                        .as_ref()
                        .and_then(|registry| {
                            registry
                                .payout_policies
                                .effective_entry_at_height(allocation.converted_at_height)
                        })
                        .is_some_and(|entry| ConversionCode::from(&entry.payout_binding) == code)
                })
            {
                converted.insert(allocation.sequence);
            }
        }
    }
    if paid.into_values().any(|mut group| {
        group.validator.is_some_and(|validator| {
            group.nominators.remove(validator);
            group.nominators.len() >= 2 && (signed.is_none() || group.replayed)
        })
    }) {
        Ok(())
    } else {
        let mut message = String::from(
            "missing funded claims by one validator and two distinct nominators from the same conversion",
        );
        if release.is_some() {
            message.push_str(" using the pinned pool and wrapper");
        }
        if signed.is_some() {
            message.push_str(
                " with direct signed payments and a rejected replay of one of those plans",
            );
        }
        if funded.is_some() {
            message.push_str(
                " funded by observed post-enactment collections with authority-paid XOR burns",
            );
        }
        Err(message)
    }
}

fn run(arguments: impl IntoIterator<Item = String>) -> Result<String, String> {
    let mut arguments = arguments.into_iter();
    let mut options = BTreeMap::new();
    let mut staking_claims = false;
    let mut staking_replay = false;
    let mut staking_funding = false;
    let mut staking_fees = false;
    while let Some(key) = arguments.next() {
        if key == "--help" {
            return Ok(
                "validation_fee_rewards_evidence_verify --proof ABS.nrt --proof-sha256 HEX --trust-anchor ABS.nrt --trust-anchor-sha256 HEX --network-id GENESIS_HASH\nOptional --require-staking-fees independently requires a successful signed bond and direct payments in the same transaction with a capped authority-paid XOR burn and a positive validation fee in the active policy's distinct asset. The price may already be active at opening.\nOptional --require-staking-claims requires one new conversion with paid claims by a validator and two distinct nominators of that validator.\nOptional --require-staking-replay also requires those direct signed claims and a later rejected resubmission of one still-valid paid plan. It implies --require-staking-claims.\nOptional --require-staking-funding implies --require-staking-replay and requires actual authority-paid XOR burns on the qualifying claims and retry. Include pricing enactment after opening, the notice interval, fee collection for the earning month and its funded conversion.\nOptional release binding requires all four --pool-artifact ABS.to --pool-sha256 HEX --wrapper-artifact ABS.to --wrapper-sha256 HEX flags. These artifacts must match the finalized closing policy and, when requiring claims, the qualifying funding conversion.\nBoth proof artifacts use canonical native Norito. Obtain the opening and closing checkpoints independently. Never derive trust inputs from the unverified proof.".into()
            );
        }
        let flag = match key.as_str() {
            "--require-staking-fees" => Some(&mut staking_fees),
            "--require-staking-claims" => Some(&mut staking_claims),
            "--require-staking-replay" => Some(&mut staking_replay),
            "--require-staking-funding" => Some(&mut staking_funding),
            _ => None,
        };
        if let Some(flag) = flag {
            if std::mem::replace(flag, true) {
                return Err(format!("duplicate {key}"));
            }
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
    staking_replay |= staking_funding;
    let mut funding = staking_funding.then(funding::Funding::default);
    let mut signed = if staking_funding {
        Some(SignedClaims::with_authority_fees())
    } else {
        staking_replay.then(SignedClaims::default)
    };
    let mut paid_bond = false;
    if verify_contracts || staking_replay || staking_fees {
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
            if index > 0 && staking_fees && !paid_bond {
                paid_bond =
                    staking_fees::qualifies(block, &authenticated_evidence, &anchor.network_id)?;
            }
            if index > 0
                && let Some(funding) = &mut funding
            {
                funding.observe(block, &authenticated_evidence, &anchor)?;
            }
            if index > 0
                && let Some(claims) = &mut signed
            {
                claims.observe(
                    &authenticated_evidence,
                    &block.evidence.records,
                    &anchor.network_id,
                )?;
            }
            closing_context_id_hex = hex::encode(authenticated_evidence.context_id().as_ref());
        }
    }
    if staking_fees && !paid_bond {
        return Err("missing a successful signed staking bond with an authority-paid XOR burn and a distinct paid validation fee in the same transaction".into());
    }
    let (verified_contract_artifacts, release) = if verify_contracts {
        let closing = proof
            .blocks
            .last()
            .ok_or("verified window has no closing block")?;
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
        (Some(artifacts), Some(ConversionCode::from(binding)))
    } else {
        (None, None)
    };
    let funded = funding.map(|evidence| evidence.conversions);
    if funded.as_ref().is_some_and(BTreeSet::is_empty) {
        return Err("no conversion funded by verified collections after observed pricing enactment and notice".into());
    }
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
    if paid_bond {
        checks.insert(STAKING_FEES_CHECK.into(), true);
    }
    if staking_claims || staking_replay {
        require_staking_claims(
            &projection.blocks,
            release,
            signed.as_ref(),
            funded.as_ref(),
        )?;
        checks.insert(STAKING_CLAIMS_CHECK.into(), true);
        if staking_replay {
            checks.insert(STAKING_REPLAY_CHECK.into(), true);
        }
        if staking_funding {
            checks.insert(STAKING_FUNDING_CHECK.into(), true);
            checks.insert(STAKING_BURNS_CHECK.into(), true);
        }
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
#[path = "validation_fee_rewards_evidence_verify/signed_claim_tests.rs"]
mod signed_claim_tests;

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

    pub(super) fn pinned_inputs(
        root: &Path,
        proof: &FeeEvidenceWindowProofV1,
        anchor: &FeeEvidenceTrustAnchorV1,
    ) -> Vec<String> {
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
        args
    }

    #[test]
    fn pinned_staking_claims_require_a_complete_authenticated_conversion_window() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let verify =
            |proof: &FeeEvidenceWindowProofV1, anchor: &FeeEvidenceTrustAnchorV1, require: bool| {
                let mut args = pinned_inputs(&root, proof, anchor);
                if require {
                    args.push("--require-staking-claims".into());
                }
                run(args)
            };
        let (proof, anchor) = certified_window();
        let verified = verify(proof, anchor, true).unwrap();
        let value: norito::json::Value = norito::json::from_str(&verified).unwrap();
        assert_eq!(value["checks"][STAKING_CLAIMS_CHECK].as_bool(), Some(true));
        let mut unsigned = pinned_inputs(&root, proof, anchor);
        unsigned.push("--require-staking-replay".into());
        assert!(
            run(unsigned)
                .unwrap_err()
                .contains("direct signed payments")
        );
        let prefix = fixture::prefix();
        let binding = fixture::binding(&prefix.network_id());
        let (paged, checkpoint) = fixture::prove(prefix, fixture::two_page_vectors(&binding));
        verify(&paged, &checkpoint, true).expect("both archive pages fund all three full claims");
        // A later independently verified checkpoint still authenticates the
        // recovered claim but omits the actual conversion.
        let (suffix, later) = fixture::advance_opening(proof, anchor);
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
                registry: block.registry.clone(),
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
    fn release_pins_must_cover_the_conversion_that_funded_the_claims() {
        let mut window = staking_window();
        let closing = &window
            .last()
            .unwrap()
            .registry
            .as_ref()
            .unwrap()
            .payout_policies
            .entries[0]
            .payout_binding;
        let release = Some(ConversionCode::from(closing));
        for change in 0..3 {
            let mut binding = closing.clone();
            match change {
                0 => binding.pool_code_hash[0] ^= 1,
                1 => binding.code_hash[0] ^= 1,
                _ => binding.min_interval_ms *= 2,
            }
            let mut candidate = staking_window();
            candidate[1]
                .registry
                .as_mut()
                .unwrap()
                .payout_policies
                .entries[0]
                .payout_binding = binding;
            require_staking_claims(&candidate, None, None, None).unwrap();
            assert_eq!(
                require_staking_claims(&candidate, release, None, None).is_ok(),
                change == 2
            );
        }
        window[1].registry = None;
        assert!(require_staking_claims(&window, release, None, None).is_err());
    }

    #[test]
    fn staking_coverage_requires_new_conversion_and_all_three_paid_beneficiaries() {
        let mut window = staking_window();
        require_staking_claims(&window, None, None, None).unwrap();
        assert!(
            require_staking_claims(&window[1..], None, None, None).is_err(),
            "opening funding"
        );
        assert!(
            require_staking_claims(&window[..3], None, None, None).is_err(),
            "unpaid shares"
        );
        for index in 0..3 {
            let removed = window[3].records.remove(index);
            assert!(
                require_staking_claims(&window, None, None, None).is_err(),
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
            require_staking_claims(&window, None, None, None).is_err(),
            "reattached source"
        );
    }

    #[test]
    fn staking_coverage_respects_native_order_recovery_and_all_outstanding_credits() {
        let mut window = staking_window();
        let page = window[2].records.pop().unwrap();
        // The entitlement executes before claims even if its key sorts later.
        window[3].records.push(page.clone());
        require_staking_claims(&window, None, None, None).unwrap();
        window[3].records.pop();
        window[1].records.push(page.clone());
        assert!(
            require_staking_claims(&window, None, None, None).is_err(),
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
            require_staking_claims(&window, None, None, None).is_err(),
            "claim ignores other credits"
        );
        for record in &mut window[3].records {
            let FeeEvidencePayloadV1::RewardClaim(claim) = &mut record.payload else {
                unreachable!()
            };
            claim.xor_minor *= 2;
        }
        require_staking_claims(&window, None, None, None).unwrap();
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
                require_staking_claims(&window, None, None, None).is_err(),
                "changed share {change}"
            );
        }
    }

    #[test]
    fn staking_claim_flag_cannot_substitute_for_the_pinned_native_proof() {
        for flag in [
            "--require-staking-fees",
            "--require-staking-claims",
            "--require-staking-replay",
            "--require-staking-funding",
        ] {
            assert_eq!(
                run([flag.to_owned()]).unwrap_err(),
                "missing --proof-sha256"
            );
            assert_eq!(
                run([flag.to_owned(), flag.to_owned()]).unwrap_err(),
                format!("duplicate {flag}")
            );
        }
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
