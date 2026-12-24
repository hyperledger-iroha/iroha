//! Authenticate native fee accounting between two independently pinned checkpoints.
//! Inputs are canonical Norito artifacts with exact SHA-256 pins. Signed staking payments,
//! claims and replay can be checked using the same certified blocks. Provider independence
//! and capacity assumptions remain external.
//!
//! One window proof is bounded in blocks and bytes. A longer period is supplied as an ordered
//! chain of windows: repeat `--proof` and `--proof-sha256` in ascending order. Each window
//! after the first must open on the exact block and certified state that the previous one
//! closed with. Only the first opening and the last closing are pinned by the operator, in
//! the single trust anchor. The windows are read, verified and released one at a time, and
//! every requested check is drawn from the joined chain. The complete record projection is
//! returned only for a chain of one window; a longer chain returns its pinned windows.
//!
//! The output names a check only when it was made. A check on one kind of record is absent
//! when no block after the opening holds such a record.
#[path = "validation_fee_rewards_evidence_verify/funding.rs"]
mod funding;
#[path = "validation_fee_rewards_evidence_verify/staking_claims.rs"]
mod staking_claims;
#[path = "validation_fee_rewards_evidence_verify/staking_fees.rs"]
mod staking_fees;

use iroha_core::validation_fee_rewards::claim_evidence::SignedClaims;
use iroha_data_model::{
    fee_evidence::{
        FeeEvidenceChainVerifierV1, FeeEvidenceFinalizedBlockV1, FeeEvidencePayloadV1,
        FeeEvidenceRecordV1, FeeEvidenceTrustAnchorV1, FeeEvidenceWindowProofV1,
    },
    sumeragi_finality::VerifiedSumeragiBlock,
    validation_fee::ValidationFeePolicyRegistryV1,
};
use norito::JsonSerialize;
use sha2::{Digest, Sha256};
use staking_claims::{ConversionCode, StakingClaims};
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
impl Projection {
    /// Retain the records of the chain's only window, including its opening block.
    fn new(network_id: String, proof: FeeEvidenceWindowProofV1) -> Self {
        Self {
            version: 1,
            network_id,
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
        }
    }
}
/// One verified window of the chain, in ascending order.
#[derive(JsonSerialize)]
struct VerifiedWindow {
    proof_sha256: String,
    opening_height: String,
    opening_block_hash: String,
    closing_height: String,
    closing_block_hash: String,
}
#[derive(JsonSerialize)]
struct Verified {
    schema: String,
    windows: Vec<VerifiedWindow>,
    trust_anchor_sha256: String,
    network_id: String,
    checks: BTreeMap<String, bool>,
    /// Absent for more than one window, which cannot be held or printed as a whole.
    authenticated_projection: Option<Projection>,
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
    windows: Vec<VerifiedWindow>,
    trust_anchor_sha256: String,
    network_id: String,
    checks: BTreeMap<String, bool>,
    authenticated_projection: Option<Projection>,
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
/// Requested conclusions, drawn from the joined chain one authenticated block at a time.
#[derive(Default)]
struct ChainEvidence {
    /// Whether a qualifying signed bond was seen, when that check is requested.
    paid_bond: Option<bool>,
    funding: Option<funding::Funding>,
    signed: Option<SignedClaims>,
    claims: Option<StakingClaims>,
    /// Checks made on records that the chain actually holds.
    recorded: BTreeSet<&'static str>,
    closing_context_id_hex: String,
}

/// The checks that verifying one record of this kind completes.
fn record_checks(payload: &FeeEvidencePayloadV1) -> &'static [&'static str] {
    match payload {
        FeeEvidencePayloadV1::RetailReceipt(_) => &["receipt_inclusion"],
        FeeEvidencePayloadV1::RewardService(_) => &["historical_validator_membership"],
        FeeEvidencePayloadV1::RewardAttempt(_) => &["original_signed_reference_reports"],
        FeeEvidencePayloadV1::RewardAllocation(_) => {
            &["conversion_inclusion", "allocation_inclusion"]
        }
        FeeEvidencePayloadV1::RewardClaim(_) => &["claim_inclusion"],
        FeeEvidencePayloadV1::RewardCustody(_) => &["reserved_funding"],
        FeeEvidencePayloadV1::PolicyRegistry(_) => &["parliament_enactments"],
        FeeEvidencePayloadV1::RetailReceiptHead(_)
        | FeeEvidencePayloadV1::RewardAllocationSource(_)
        | FeeEvidencePayloadV1::RewardExposure(_)
        | FeeEvidencePayloadV1::RewardEntitlement(_)
        | FeeEvidencePayloadV1::RewardBeneficiaryAlias(_)
        | FeeEvidencePayloadV1::RewardBeneficiaryRevision(_) => &[],
    }
}

impl ChainEvidence {
    /// Follow the next block after the chain's opening checkpoint.
    fn observe(
        &mut self,
        block: &FeeEvidenceFinalizedBlockV1,
        verified: &VerifiedSumeragiBlock,
        anchor: &FeeEvidenceTrustAnchorV1,
    ) -> Result<(), String> {
        if self.paid_bond == Some(false) {
            self.paid_bond = Some(staking_fees::qualifies(
                block,
                verified,
                &anchor.network_id,
            )?);
        }
        if let Some(funding) = &mut self.funding {
            funding.observe(block, verified, anchor)?;
        }
        if let Some(signed) = &mut self.signed {
            signed.observe(verified, &block.evidence.records, &anchor.network_id)?;
        }
        // Claims depend on the signed payments and funded conversions up to this block.
        if let Some(claims) = &mut self.claims {
            claims.observe(
                block.registry.as_ref(),
                &block.evidence.records,
                self.signed.as_ref(),
                self.funding.as_ref().map(|funding| &funding.conversions),
            )?;
        }
        self.recorded.extend(
            block
                .evidence
                .records
                .iter()
                .flat_map(|record| record_checks(&record.payload)),
        );
        self.closing_context_id_hex = hex::encode(verified.context_id().as_ref());
        Ok(())
    }
}

fn run(arguments: impl IntoIterator<Item = String>) -> Result<String, String> {
    let mut arguments = arguments.into_iter();
    let mut options = BTreeMap::new();
    let (mut proofs, mut proof_pins) = (Vec::new(), Vec::new());
    let mut staking_claims = false;
    let mut staking_replay = false;
    let mut staking_funding = false;
    let mut staking_fees = false;
    while let Some(key) = arguments.next() {
        if key == "--help" {
            return Ok(
                "validation_fee_rewards_evidence_verify --proof ABS.nrt --proof-sha256 HEX [--proof ABS.nrt --proof-sha256 HEX ...] --trust-anchor ABS.nrt --trust-anchor-sha256 HEX --network-id GENESIS_HASH\nRepeat --proof and --proof-sha256 in ascending order for a period that needs more than one window. Each window must open on the exact block and certified state that the previous one closed with. The trust anchor pins the first opening and the last closing. The checks apply to the joined chain. A check on one kind of record is reported only when a block after the opening holds such a record. The complete record projection is returned only for one window.\nOptional --require-staking-fees independently requires a successful signed bond and direct payments in the same transaction with a capped authority-paid XOR burn and a positive validation fee in the active policy's distinct asset. The price may already be active at opening.\nOptional --require-staking-claims requires one new conversion with paid claims by a validator and two distinct nominators of that validator.\nOptional --require-staking-replay also requires those direct signed claims and a later rejected resubmission of one still-valid paid plan. It implies --require-staking-claims.\nOptional --require-staking-funding implies --require-staking-replay and requires actual authority-paid XOR burns on the qualifying claims and retry. Include pricing enactment after opening, the notice interval, fee collection for the earning month and its funded conversion.\nOptional release binding requires all four --pool-artifact ABS.to --pool-sha256 HEX --wrapper-artifact ABS.to --wrapper-sha256 HEX flags. These artifacts must match the finalized closing policy and, when requiring claims, the qualifying funding conversion.\nBoth proof artifacts use canonical native Norito. Obtain the opening and closing checkpoints independently. Never derive trust inputs from the unverified proof.".into()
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
        if let Some(windows) = match key.as_str() {
            "--proof" => Some(&mut proofs),
            "--proof-sha256" => Some(&mut proof_pins),
            _ => None,
        } {
            windows.push(arguments.next().ok_or("missing argument value")?);
            continue;
        }
        if ![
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
    for (name, windows) in [("--proof-sha256", &proof_pins), ("--proof", &proofs)] {
        if windows.is_empty() {
            return Err(format!("missing {name}"));
        }
    }
    if proofs.len() != proof_pins.len() {
        return Err("every --proof window needs its own --proof-sha256".into());
    }
    let anchor_pin = value("--trust-anchor-sha256")?;
    let anchor_bytes = read_pinned(value("--trust-anchor")?, anchor_pin, MAX_ANCHOR_BYTES)?;
    let anchor: FeeEvidenceTrustAnchorV1 = norito::decode_canonical(&anchor_bytes)
        .map_err(|e| format!("noncanonical independent trust anchor: {e}"))?;
    let network = hex::encode(anchor.network_id.as_bytes());
    if value("--network-id")? != network {
        return Err("independent checkpoint network differs from expected network".into());
    }
    let contract_options = [
        "--pool-artifact",
        "--pool-sha256",
        "--wrapper-artifact",
        "--wrapper-sha256",
    ];
    let verify_contracts = contract_options
        .iter()
        .any(|key| options.contains_key(*key));
    staking_replay |= staking_funding;
    staking_claims |= staking_replay;
    let mut evidence = ChainEvidence {
        paid_bond: staking_fees.then_some(false),
        funding: staking_funding.then(funding::Funding::default),
        signed: if staking_funding {
            Some(SignedClaims::with_authority_fees())
        } else {
            staking_replay.then(SignedClaims::default)
        },
        claims: staking_claims.then(StakingClaims::default),
        ..ChainEvidence::default()
    };
    // Hold one decoded window at a time. Nothing is concluded before the chain finishes.
    let mut chain = FeeEvidenceChainVerifierV1::new(&anchor)?;
    let mut windows = Vec::with_capacity(proofs.len());
    let mut closing_registry = None;
    let mut projection = None;
    for (path, pin) in proofs.iter().zip(&proof_pins) {
        let proof_bytes = read_pinned(path, pin, MAX_PROOF_BYTES)?;
        let proof: FeeEvidenceWindowProofV1 = norito::decode_canonical(&proof_bytes)
            .map_err(|e| format!("noncanonical native fee proof: {e}"))?;
        drop(proof_bytes);
        chain.verify_window(&proof, |block, verified| {
            evidence.observe(block, verified, &anchor)
        })?;
        if let Some(claims) = &mut evidence.claims {
            claims.settle(evidence.signed.as_ref());
        }
        let (Some(opening), Some(closing)) = (proof.blocks.first(), proof.blocks.last()) else {
            return Err("verified window has no blocks".into());
        };
        windows.push(VerifiedWindow {
            proof_sha256: pin.clone(),
            opening_height: opening.finality.height().to_string(),
            opening_block_hash: hex::encode(opening.header().hash().as_ref()),
            closing_height: closing.finality.height().to_string(),
            closing_block_hash: hex::encode(closing.header().hash().as_ref()),
        });
        closing_registry.clone_from(&closing.registry);
        if proofs.len() == 1 {
            projection = Some(Projection::new(network.clone(), proof));
        }
    }
    chain.finish()?;
    let paid_bond = evidence.paid_bond == Some(true);
    if staking_fees && !paid_bond {
        return Err("missing a successful signed staking bond with an authority-paid XOR burn and a distinct paid validation fee in the same transaction".into());
    }
    let mut registry_snapshot_hash_hex = String::new();
    let (verified_contract_artifacts, release) = if verify_contracts {
        let registry = closing_registry.ok_or("closing conversion registry is absent")?;
        registry_snapshot_hash_hex =
            hex::encode(registry.snapshot_hash().map_err(|e| e.to_string())?);
        let binding = &registry
            .payout_policies
            .effective_entry_at_height(anchor.closing_height)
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
    if evidence
        .funding
        .as_ref()
        .is_some_and(|funding| funding.conversions.is_empty())
    {
        return Err("no conversion funded by verified collections after observed pricing enactment and notice".into());
    }
    let mut checks: BTreeMap<String, bool> = [
        "native_canonical_decoding",
        "network_and_checkpoint",
        "complete_accounting_window",
    ]
    .into_iter()
    .chain(evidence.recorded)
    .map(|name| (name.to_owned(), true))
    .collect();
    if paid_bond {
        checks.insert(STAKING_FEES_CHECK.into(), true);
    }
    if let Some(claims) = evidence.claims {
        claims.require(release, evidence.signed.as_ref(), staking_funding)?;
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
        windows,
        trust_anchor_sha256: anchor_pin.into(),
        network_id: network,
        checks,
        authenticated_projection: projection,
    };
    let output = if let Some(verified_contract_artifacts) = verified_contract_artifacts {
        norito::json::to_json(&VerifiedWithContracts {
            schema: "iroha.validation_fee_rewards.release_verified.v1".into(),
            closing_context_id_hex: evidence.closing_context_id_hex,
            registry_snapshot_hash_hex,
            windows: result.windows,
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
        pinned_chain(root, std::slice::from_ref(proof), anchor)
    }

    /// Write every window to its own file and pin them in the given order.
    pub(super) fn pinned_chain(
        root: &Path,
        windows: &[FeeEvidenceWindowProofV1],
        anchor: &FeeEvidenceTrustAnchorV1,
    ) -> Vec<String> {
        let mut args = vec![
            "--network-id".into(),
            hex::encode(anchor.network_id.as_bytes()),
        ];
        let anchor = ("trust-anchor", norito::encode_canonical(anchor).unwrap());
        let windows = windows
            .iter()
            .map(|window| ("proof", norito::encode_canonical(window).unwrap()));
        for (index, (name, bytes)) in std::iter::once(anchor).chain(windows).enumerate() {
            let file = root.join(format!("{name}-{index}"));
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
        let projected = value["authenticated_projection"]["blocks"]
            .as_array()
            .unwrap();
        assert_eq!(projected.len(), proof.blocks.len());
        assert_eq!(value["windows"].as_array().unwrap().len(), 1);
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
        // Each report names exactly the kinds of record that its own chain holds.
        for (output, window) in [(&verified, proof), (&ordinary, &suffix)] {
            let value: norito::json::Value = norito::json::from_str(output).unwrap();
            let mut expected = window.blocks[1..]
                .iter()
                .flat_map(|block| &block.evidence.records)
                .flat_map(|record| record_checks(&record.payload).iter().copied())
                .chain([
                    "native_canonical_decoding",
                    "network_and_checkpoint",
                    "complete_accounting_window",
                ])
                .collect::<BTreeSet<_>>();
            if output == &verified {
                expected.insert(STAKING_CLAIMS_CHECK);
            }
            let checks = value["checks"].as_object().unwrap();
            assert_eq!(
                checks.keys().map(String::as_str).collect::<BTreeSet<_>>(),
                expected
            );
            assert!(checks.values().all(|check| check.as_bool() == Some(true)));
        }
        assert!(verified.contains("\"conversion_inclusion\""));
        assert!(ordinary.contains("\"claim_inclusion\""));
        assert!(!ordinary.contains("\"conversion_inclusion\""));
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

    /// Follow every block after the opening, in the order the chain verifier observes them.
    fn require_staking_claims(
        blocks: &[BlockProjection],
        release: Option<ConversionCode>,
        signed: Option<&SignedClaims>,
        funded: Option<&BTreeSet<u64>>,
    ) -> Result<(), String> {
        let mut claims = StakingClaims::default();
        for block in blocks.iter().skip(1) {
            claims.observe(block.registry.as_ref(), &block.records, signed, funded)?;
        }
        claims.require(release, signed, funded.is_some())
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
    fn every_window_needs_its_own_pin_in_chain_order() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (proof, anchor) = certified_window();
        let windows = fixture::split(proof, &[1]);
        let args = pinned_chain(&root, &windows, anchor);
        run(args.clone()).unwrap();
        let pins = args
            .iter()
            .enumerate()
            .filter_map(|(index, arg)| (arg == "--proof-sha256").then_some(index))
            .collect::<Vec<_>>();
        let mut unpaired = args.clone();
        unpaired.drain(pins[1]..pins[1] + 2);
        assert_eq!(
            run(unpaired).unwrap_err(),
            "every --proof window needs its own --proof-sha256"
        );
        let mut swapped = args.clone();
        swapped.swap(pins[0] + 1, pins[1] + 1);
        assert_eq!(run(swapped).unwrap_err(), "input artifact SHA-256 mismatch");
        let mut twice = args;
        twice.extend(["--network-id".into(), "00".into()]);
        assert_eq!(
            run(twice).unwrap_err(),
            "unknown or duplicate verifier argument"
        );
        let only_pins = ["--proof-sha256".to_owned(), "00".to_owned()];
        assert_eq!(run(only_pins).unwrap_err(), "missing --proof");
    }

    #[test]
    fn settling_between_windows_keeps_the_conclusion_and_the_release_pin() {
        let window = staking_window();
        let code = ConversionCode::from(
            &window[1].registry.as_ref().unwrap().payout_policies.entries[0].payout_binding,
        );
        // Settling after every block, as between windows, keeps the same conclusion.
        for settle_from in 1..=window.len() {
            let mut claims = StakingClaims::default();
            for (index, block) in window.iter().enumerate().skip(1) {
                claims
                    .observe(block.registry.as_ref(), &block.records, None, None)
                    .unwrap();
                if index >= settle_from {
                    claims.settle(None);
                }
            }
            claims.require(Some(code), None, false).unwrap();
        }
        // An unpinned conversion that qualified first must not stand in for the release.
        let mut other = staking_window();
        other[1].registry.as_mut().unwrap().payout_policies.entries[0]
            .payout_binding
            .code_hash[0] ^= 1;
        let mut claims = StakingClaims::default();
        for block in &other[1..] {
            claims
                .observe(block.registry.as_ref(), &block.records, None, None)
                .unwrap();
            claims.settle(None);
        }
        assert!(
            claims
                .require(Some(code), None, false)
                .unwrap_err()
                .contains("using the pinned pool and wrapper")
        );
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
