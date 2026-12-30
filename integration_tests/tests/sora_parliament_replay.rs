//! Offline public-evidence replay for the two SORA Parliament economic exercises.
//!
//! Supply the independently provisioned genesis signer, hash and observed tip
//! (height and context). No peer, private key or local node storage is used.
//! The funded replay checks the result of each signed movement. The admission
//! replay checks signed requests and the recorded, uncertified queue replies.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::Path,
};

use eyre::{Result, WrapErr as _, ensure, eyre};
use iroha_crypto::Hash;
use iroha_data_model::{
    Level, NetworkId, ValidationFail,
    block::SignedBlock,
    governance::economics::{ActionV1, OperationV1},
    isi::{
        BurnBox, InstructionBox, Log, MintBox, TransferBox,
        error::InstructionExecutionError,
        escrow::{CancelAssetLock, DrawdownAssetLock, OpenAssetLock},
        producer_finance::ExecuteEconomicOperationV1,
    },
    parameter::fastpq_source::FastpqSourcePolicyV1,
    prelude::{AccountId, AssetDefinitionId, AssetId, EscrowId, Quantity},
    sumeragi_finality::{FinalityValidator, SumeragiFinalityProof, SumeragiFinalityVerifier},
    transaction::{
        Executable, SignedTransaction, TransactionEntrypoint, error::TransactionRejectionReason,
    },
};
use iroha_model_base::domain::DomainId;
use iroha_version::codec::DecodeVersioned as _;

const SEATS: usize = 4;
// The fixture allocates these roles in fee-funding order before opening locks.
const FUNDED_ROLES: [&str; 11] = [
    "producer",
    "supplier",
    "lender",
    "underwriter",
    "inspector",
    "customer",
    "costs",
    "boat1",
    "boat2",
    "boat3",
    "boat4",
];
/// The two expected histories have distinct evidence and height requirements.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sample {
    /// An existing-money order using native locks.
    Funded,
    /// No economic handler in the baseline selection.
    Admission,
}

fn read(path: &Path) -> Result<Vec<u8>> {
    const MAX: u64 = 16 * 1024 * 1024;
    let meta = fs::symlink_metadata(path).wrap_err_with(|| path.display().to_string())?;
    ensure!(
        meta.is_file() && meta.len() <= MAX,
        "invalid evidence file {}",
        path.display()
    );
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == meta.len(),
        "changed evidence file {}",
        path.display()
    );
    Ok(bytes)
}

fn compare(path: &Path, expected: &str) -> Result<()> {
    ensure!(
        read(path)? == expected.as_bytes(),
        "mismatched {}",
        path.display()
    );
    Ok(())
}

fn instruction<T: 'static>(item: &InstructionBox) -> Result<&T> {
    item.as_any()
        .downcast_ref()
        .ok_or_else(|| eyre!("expected {}", std::any::type_name::<T>()))
}

fn signed_items(tx: &SignedTransaction, network: NetworkId) -> Result<&[InstructionBox]> {
    tx.verify_signature()?;
    ensure!(
        tx.network_id() == Some(&network),
        "transaction names another network"
    );
    let Executable::Instructions(items) = tx.instructions() else {
        return Err(eyre!("expected a direct instruction"));
    };
    Ok(items.as_ref())
}

fn sole(tx: &SignedTransaction, network: NetworkId) -> Result<&InstructionBox> {
    let items = signed_items(tx, network)?;
    ensure!(items.len() == 1, "expected one instruction");
    Ok(&items[0])
}

fn successful_input(block: &SignedBlock) -> Result<&SignedTransaction> {
    let [TransactionEntrypoint::External(tx)] = block.external_entrypoints_slice() else {
        return Err(eyre!("expected one control or funding transaction"));
    };
    ensure!(
        block
            .network_output_at(0)
            .is_some_and(|(_, out)| out.result.is_ok()),
        "control or fee funding failed"
    );
    Ok(tx)
}

fn admission(dir: &Path, network: NetworkId, applicant: &AccountId) -> Result<()> {
    let mut submissions = BTreeSet::new();
    for height in 2..=4 {
        let root = dir.join(format!("admission-{height}"));
        let bytes = read(&root.join("signed-request.wire"))?;
        let tx = SignedTransaction::decode_all_versioned(&bytes)?;
        let request = instruction::<ExecuteEconomicOperationV1>(sole(&tx, network)?)?;
        let expected = OperationV1 {
            facility: [1; 32],
            business: [2; 32],
            mandate: [3; 32],
            operation: [4; 32],
            prior: 0,
            action: ActionV1::Release([if height == 4 { 6 } else { 5 }; 32]),
        };
        ensure!(
            request.operation() == Ok(expected),
            "unexpected request at {height}"
        );
        ensure!(
            tx.authority() == applicant,
            "request signer differs from certified control"
        );
        // The business operation repeats across the restart, but the client
        // prepares a fresh signed intent after each certified control.
        let id = tx.try_hash_as_entrypoint()?;
        ensure!(
            submissions.insert(id),
            "reused admission request at {height}"
        );
        for seat in 0..SEATS {
            let refusal: iroha_torii_shared::ErrorEnvelope =
                norito::decode_canonical(&read(&root.join(format!("refusal-{seat}.nrt")))?)?;
            ensure!(
                refusal.code == "definition_inactive"
                    && refusal.details.is_some_and(|d| {
                        d.reject_code.as_deref() == Some("PRTRY:RUNTIME_REJECTED")
                            && d.retry_after_seconds.is_none()
                            && d.entrypoint_hash.is_none_or(|hash| hash == id.to_string())
                    }),
                "unexpected refusal for request {height} on validator {seat}"
            );
        }
    }
    Ok(())
}

/// Each party must keep its own account across the entire history.
#[derive(Default)]
struct Parties(BTreeMap<&'static str, AccountId>);

impl Parties {
    fn bind(&mut self, role: &'static str, account: &AccountId) -> Result<()> {
        if let Some(prior) = self.0.get(role) {
            ensure!(account == prior, "changed {role}");
        } else {
            ensure!(
                !self.0.values().any(|prior| prior == account),
                "overlapping {role}"
            );
            self.0.insert(role, account.clone());
        }
        Ok(())
    }
}

fn sample_asset() -> Result<AssetDefinitionId> {
    Ok(AssetDefinitionId::derive_from_components(
        DomainId::try_new("wonderland", "universal")?,
        "sample_shell".parse()?,
    ))
}

// Match the eight genesis mints to the independently observed fee recipients.
// Sample principal and the fee asset must stay distinct throughout.
fn opening_mints(genesis: &SignedBlock, parties: &Parties) -> Result<()> {
    let asset = sample_asset()?;
    let mut expected = BTreeMap::new();
    for (role, amount) in [
        ("producer", 200_u64),
        ("lender", 800),
        ("underwriter", 200),
        ("customer", 2_200),
        ("boat1", 50),
        ("boat2", 50),
        ("boat3", 50),
        ("boat4", 50),
    ] {
        let account = parties.0.get(role).ok_or_else(|| eyre!("missing {role}"))?;
        expected.insert(
            AssetId::of(asset.clone(), account.clone()),
            Quantity::from(amount),
        );
    }
    for tx in genesis.external_transactions() {
        let Executable::Instructions(items) = tx.instructions() else {
            return Err(eyre!("unexpected genesis executable"));
        };
        for item in items.iter() {
            let isi = item.as_any();
            if let Some(MintBox::Asset(mint)) = isi.downcast_ref::<MintBox>()
                && mint.destination.definition() == &asset
            {
                ensure!(
                    expected.remove(&mint.destination).as_ref() == Some(&mint.object),
                    "incorrect or duplicate sample allocation"
                );
            }
            ensure!(
                !matches!(isi.downcast_ref::<BurnBox>(), Some(BurnBox::Asset(b)) if b.destination.definition() == &asset)
                    && !matches!(isi.downcast_ref::<TransferBox>(), Some(TransferBox::Asset(t)) if t.source.definition() == &asset),
                "unexpected sample movement at genesis"
            );
        }
    }
    ensure!(expected.is_empty(), "incomplete genesis allocations");
    Ok(())
}

fn fee_batch(
    tx: &SignedTransaction,
    network: NetworkId,
    fee: &AssetDefinitionId,
    roles: &[&'static str],
    parties: &mut Parties,
) -> Result<()> {
    let items = signed_items(tx, network)?;
    ensure!(items.len() == roles.len(), "incorrect fee batch size");
    parties.bind("fee payer", tx.authority())?;
    let source = AssetId::of(fee.clone(), tx.authority().clone());
    for (item, &role) in items.iter().zip(roles) {
        let TransferBox::Asset(transfer) = instruction::<TransferBox>(item)? else {
            return Err(eyre!("expected a fee transfer"));
        };
        ensure!(
            transfer.source == source && transfer.object == Quantity::from(10_000_u32),
            "incorrect fee transfer to {role}"
        );
        parties.bind(role, &transfer.destination)?;
    }
    Ok(())
}

// The final 19 blocks start with the protection lock and end with the
// publication witness. Preliminary fee batches use another denomination.
fn funded(block: &SignedBlock, network: NetworkId, step: u64, parties: &mut Parties) -> Result<()> {
    let [TransactionEntrypoint::External(tx)] = block.external_entrypoints_slice() else {
        return Err(eyre!("expected one external input"));
    };
    let item = sole(tx, network)?;
    let from = tx.authority();
    let output = &block
        .network_output_at(0)
        .ok_or_else(|| eyre!("missing outcome"))?
        .1
        .result;
    let refusal = match step {
        7 => Some("only release authority may draw down lock"),
        10 => Some("asset lock remaining amount changed since the drawdown was prepared"),
        17 => Some("only locked asset locks can be drawn down"),
        _ => None,
    };
    let expected = refusal.map(|message| {
        TransactionRejectionReason::Validation(ValidationFail::InstructionFailed(
            InstructionExecutionError::InvariantViolation(message.to_owned().into()),
        ))
    });
    ensure!(
        output.as_ref().err() == expected.as_ref(),
        "unexpected execution outcome"
    );
    let principal = EscrowId::new(Hash::new("article 18 samples and report"));
    let protection = EscrowId::new(Hash::new("article 18 first loss"));
    let asset = sample_asset()?;
    match step {
        0 | 1 => {
            let (source, to, id, amount) = if step == 0 {
                ("underwriter", "lender", protection, 200_u64)
            } else {
                ("lender", "supplier", principal, 800)
            };
            let lock = instruction::<OpenAssetLock>(item)?;
            parties.bind(source, from)?;
            parties.bind(to, &lock.destination)?;
            parties.bind(
                "inspector",
                lock.release_authority
                    .as_ref()
                    .ok_or_else(|| eyre!("missing inspector"))?,
            )?;
            ensure!(
                lock.escrow_id == id
                    && lock.asset_definition == asset
                    && lock.amount == Quantity::from(amount)
                    && lock.expires_at_ms.is_none()
                    && lock.evidence_hashes == [Hash::new("synthetic frozen sample terms")],
                "incorrect lock"
            );
        }
        7 | 8 | 10 | 11 | 17 => {
            parties.bind(if step == 7 { "supplier" } else { "inspector" }, from)?;
            let (n, prior) = match step {
                7 | 8 => (500_u64, 800_u64),
                10 => (100, 800),
                _ => (300, 300),
            };
            let draw = instruction::<DrawdownAssetLock>(item)?;
            ensure!(
                draw == &DrawdownAssetLock::new(
                    principal,
                    Quantity::from(n),
                    Quantity::from(prior)
                ),
                "incorrect draw"
            );
        }
        9 | 18 => {
            let (role, label) = if step == 9 {
                ("inspector", "restored inspector admission control")
            } else {
                ("fee payer", "funded sample publication witness")
            };
            parties.bind(role, from)?;
            ensure!(
                instruction::<Log>(item)? == &Log::new(Level::INFO, label.to_owned()),
                "wrong sample control"
            );
        }
        16 => {
            parties.bind("underwriter", from)?;
            let release = instruction::<CancelAssetLock>(item)?;
            ensure!(
                release == &CancelAssetLock::new(protection, Quantity::from(200_u64)),
                "incorrect refund"
            );
        }
        _ => {
            let (source, to, n) = match step {
                2 => ("producer", "supplier", 200_u64),
                3..=6 => (
                    ["boat1", "boat2", "boat3", "boat4"][(step - 3) as usize],
                    "supplier",
                    50,
                ),
                12 => ("customer", "producer", 2200),
                13 => ("producer", "costs", 1200),
                14 => ("producer", "lender", 800),
                15 => ("producer", "underwriter", 40),
                _ => return Err(eyre!("unexpected step")),
            };
            let TransferBox::Asset(transfer) = instruction::<TransferBox>(item)? else {
                return Err(eyre!("expected asset transfer"));
            };
            parties.bind(source, from)?;
            parties.bind(to, &transfer.destination)?;
            ensure!(
                transfer.source == AssetId::of(asset, from.clone())
                    && transfer.object == Quantity::from(n),
                "incorrect transfer"
            );
        }
    }
    Ok(())
}

/// Authenticate each seat against the same independently provisioned pins.
/// Queue reply contents can be checked but have no consensus signature.
pub(crate) fn verify(
    case: Sample,
    dir: &Path,
    signer: &str,
    genesis: &str,
    tip: u64,
    context: &str,
) -> Result<()> {
    let batch_size = usize::try_from(FastpqSourcePolicyV1::bootstrap().intrinsic.max_transcripts)?;
    ensure!(batch_size > 0, "unsupported fee batch size");
    let expected_tip = match case {
        Sample::Funded => 1 + u64::try_from(FUNDED_ROLES.len().div_ceil(batch_size))? + 19,
        Sample::Admission => 4,
    };
    ensure!(tip == expected_tip, "unexpected case or height");
    compare(&dir.join("signer.pub"), signer)?;
    compare(&dir.join("genesis.hash"), genesis)?;
    let manifest = norito::json::from_slice(&read(&dir.join("manifest.json"))?)?;
    let anchor = iroha_genesis::validate_prepared_genesis_bundle(
        &read(&dir.join("genesis.wire"))?,
        &manifest,
        &signer.parse()?,
        genesis.parse()?,
    )?;
    let network = NetworkId::from_genesis_hash(anchor.block().hash());
    let chain = manifest.chain_id().as_ref();
    ensure!(
        anchor.validator_pops().len() == SEATS,
        "unexpected committee"
    );
    let fee_asset = if case == Sample::Funded {
        let fee = iroha_genesis::signed_genesis_root_fee_policy(anchor.block())?.fee_asset_id;
        ensure!(
            fee != sample_asset()?,
            "sample principal cannot pay network fees"
        );
        Some(fee)
    } else {
        None
    };
    let mut applicant = None;
    for seat in 0..SEATS {
        let validators = anchor
            .validator_pops()
            .iter()
            .map(|(key, pop)| FinalityValidator {
                public_key: key.clone(),
                proof_of_possession: pop.clone(),
            })
            .collect();
        let mut verifier = SumeragiFinalityVerifier::new(anchor.block(), chain, validators)?;
        let mut previous = None;
        let mut parties = Parties::default();
        let mut batches = FUNDED_ROLES.chunks(batch_size);
        for h in 1..=tip {
            let file = dir.join(format!("validator-{seat}/{h:04}.nrt"));
            let proof: SumeragiFinalityProof = norito::decode_canonical(&read(&file)?)?;
            let cut = verifier.verify(&proof)?;
            ensure!(
                cut.height() == h && cut.header().prev_block_hash() == previous,
                "broken parent at {h}"
            );
            previous = Some(cut.block().hash());
            let id = cut.context_id().to_string();
            compare(&dir.join(format!("{h:04}.context")), &id)?;
            if h == tip {
                ensure!(id == context, "unexpected final context");
            }
            compare(
                &dir.join(format!("{h:04}.executed")),
                &hex::encode(cut.execution().world_state_root.0),
            )?;
            if h > 1 {
                cut.verify_global_scope(network, chain)?;
                compare(
                    &dir.join(format!("{:04}.published", h - 1)),
                    &hex::encode(cut.execution().parent_world_state_root.0),
                )?;
                if let Some(fee) = &fee_asset {
                    if let Some(roles) = batches.next() {
                        let tx = successful_input(cut.block())?;
                        fee_batch(tx, network, fee, roles, &mut parties)?;
                    } else {
                        funded(cut.block(), network, h - (tip - 18), &mut parties)
                            .wrap_err_with(|| format!("validator {seat} at height {h}"))?;
                    }
                } else {
                    let tx = successful_input(cut.block())?;
                    ensure!(
                        instruction::<Log>(sole(tx, network)?)?
                            == &Log::new(
                                Level::INFO,
                                "economic refusal admission control".to_owned()
                            ),
                        "wrong admission control"
                    );
                    ensure!(
                        applicant.get_or_insert_with(|| tx.authority().clone()) == tx.authority(),
                        "changed control signer"
                    );
                }
            }
        }
        if case == Sample::Funded {
            opening_mints(anchor.block(), &parties)?;
        }
    }
    if case == Sample::Admission {
        admission(
            dir,
            network,
            applicant
                .as_ref()
                .ok_or_else(|| eyre!("missing control signer"))?,
        )?;
    }
    println!(
        "{case:?} verified on {SEATS} validators through height {tip}. Last authenticated publication at {}. Queue replies are uncertified.",
        tip - 1
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::{
        isi::Transfer,
        transaction::{FeePaymentIntent, TransactionBuilder},
    };
    use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID, CARPENTER_ID};
    use iroha_torii_shared::{ErrorDetails, ErrorEnvelope};

    fn draft() -> (NetworkId, TransactionBuilder) {
        let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            Hash::new("sample replay"),
        ));
        let tx = TransactionBuilder::new(
            network,
            ALICE_ID.clone(),
            FeePaymentIntent::authority(Vec::new(), None),
        );
        (network, tx)
    }

    #[test]
    fn admission_requires_fresh_requests_from_the_control_signer() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (network, _) = draft();
        let response =
            ErrorEnvelope::new("definition_inactive", "test").with_details(ErrorDetails {
                reject_code: Some("PRTRY:RUNTIME_REJECTED".to_owned()),
                ..ErrorDetails::default()
            });
        for height in 2_u32..=4 {
            let root = dir.path().join(format!("admission-{height}"));
            fs::create_dir(&root)?;
            let request = ExecuteEconomicOperationV1::new(&OperationV1 {
                facility: [1; 32],
                business: [2; 32],
                mandate: [3; 32],
                operation: [4; 32],
                prior: 0,
                action: ActionV1::Release([if height == 4 { 6 } else { 5 }; 32]),
            })
            .unwrap();
            let (_, mut tx) = draft();
            tx.set_nonce(height.try_into()?);
            let tx = tx
                .with_instructions([request])
                .try_sign(ALICE_KEYPAIR.private_key())?;
            fs::write(root.join("signed-request.wire"), tx.encode_wire_v1()?)?;
            for seat in 0..SEATS {
                fs::write(
                    root.join(format!("refusal-{seat}.nrt")),
                    norito::encode_canonical(&response)?,
                )?;
            }
        }
        admission(dir.path(), network, &ALICE_ID)?;
        assert!(admission(dir.path(), network, &BOB_ID).is_err());
        fs::copy(
            dir.path().join("admission-2/signed-request.wire"),
            dir.path().join("admission-3/signed-request.wire"),
        )?;
        assert!(admission(dir.path(), network, &ALICE_ID).is_err());
        Ok(())
    }

    #[test]
    fn fee_funding_binds_amount_denomination_and_unique_roles() -> Result<()> {
        let fee = AssetDefinitionId::derive_from_components(
            DomainId::try_new("wonderland", "universal")?,
            "sample_fee".parse()?,
        );
        let source = AssetId::of(fee.clone(), ALICE_ID.clone());
        let check = |n: u32, recipient: &AccountId, asset: &AssetDefinitionId| -> Result<Parties> {
            let (network, tx) = draft();
            let tx = tx
                .with_instructions([
                    Transfer::asset_quantity(source.clone(), 10_000_u32, BOB_ID.clone()),
                    Transfer::asset_quantity(source.clone(), n, recipient.clone()),
                ])
                .try_sign(ALICE_KEYPAIR.private_key())?;
            let mut parties = Parties::default();
            fee_batch(&tx, network, asset, &FUNDED_ROLES[..2], &mut parties)?;
            Ok(parties)
        };
        let mut parties = check(10_000, &CARPENTER_ID, &fee)?;
        parties.bind("producer", &BOB_ID)?;
        parties.bind("supplier", &CARPENTER_ID)?;
        assert!(parties.bind("supplier", &BOB_ID).is_err());
        assert!(check(9_999, &CARPENTER_ID, &fee).is_err());
        assert!(check(10_000, &BOB_ID, &fee).is_err());
        assert!(check(10_000, &CARPENTER_ID, &sample_asset()?).is_err());
        Ok(())
    }
}
