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
use norito::{json, json::Value};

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

// Independent double entry for the certified sample instructions. Fee transfers
// bind the role labels to distinct accounts. The two locks are separate pockets
// of the same circulating principal, never extra supply.
#[derive(Default)]
struct Balances(BTreeMap<&'static str, Quantity>);

impl Balances {
    fn get(&self, role: &str) -> Quantity {
        self.0.get(role).cloned().unwrap_or_else(Quantity::zero)
    }

    fn snapshot(&self, height: u64, refusal: Option<&str>) -> Value {
        let balances: BTreeMap<_, _> = FUNDED_ROLES
            .into_iter()
            .chain(["principal lock", "protection lock"])
            .map(|role| (role.to_owned(), self.get(role).to_string()))
            .collect();
        json!({"height": height, "refusal": refusal, "balances": (balances)})
    }

    fn transfer(&mut self, from: &'static str, to: &'static str, amount: &Quantity) -> Result<()> {
        ensure!(from != to && !amount.is_zero(), "empty sample movement");
        let debit = self.get(from).checked_sub(amount)?;
        let credit = self.get(to).checked_add(amount)?;
        self.0.insert(from, debit);
        self.0.insert(to, credit);
        Ok(())
    }

    fn reconcile(&self, step: u64) -> Result<()> {
        let total = self
            .0
            .values()
            .try_fold(Quantity::zero(), |a, b| a.checked_add(b))?;
        ensure!(total == Quantity::from(3600_u64), "changed sample supply");
        let principal = match step {
            1..=7 => 800_u64,
            8..=10 => 300,
            _ => 0,
        };
        let protection = if step < 16 { 200_u64 } else { 0 };
        let supplier = match step {
            0..=1 => 0_u64,
            2..=6 => 200 + 50 * (step - 2),
            7 => 400,
            8..=10 => 900,
            _ => 1200,
        };
        for (role, amount) in [
            ("principal lock", principal),
            ("protection lock", protection),
            ("supplier", supplier),
        ] {
            ensure!(
                self.get(role) == Quantity::from(amount),
                "unexpected {role} at step {step}"
            );
        }
        if step >= 16 {
            // These five balances exhaust the nonnegative supply, including
            // after the refused draw and its publication witness.
            for (role, amount) in [
                ("producer", 160_u64),
                ("costs", 1200),
                ("lender", 800),
                ("underwriter", 240),
            ] {
                ensure!(
                    self.get(role) == Quantity::from(amount),
                    "incorrect closing {role}"
                );
            }
        }
        Ok(())
    }
}

// Match the eight genesis mints to the independently observed fee recipients.
// Sample principal and the fee asset must stay distinct throughout.
fn opening_mints(genesis: &SignedBlock, parties: &Parties) -> Result<Balances> {
    let asset = sample_asset()?;
    let mut expected = BTreeMap::new();
    let mut balances = Balances::default();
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
            (role, Quantity::from(amount)),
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
                let (role, amount) = expected
                    .remove(&mint.destination)
                    .ok_or_else(|| eyre!("unknown or duplicate sample allocation"))?;
                ensure!(mint.object == amount, "incorrect sample allocation");
                balances.0.insert(role, mint.object.clone());
            }
            ensure!(
                !matches!(isi.downcast_ref::<BurnBox>(), Some(BurnBox::Asset(b)) if b.destination.definition() == &asset)
                    && !matches!(isi.downcast_ref::<TransferBox>(), Some(TransferBox::Asset(t)) if t.source.definition() == &asset),
                "unexpected sample movement at genesis"
            );
        }
    }
    ensure!(expected.is_empty(), "incomplete genesis allocations");
    Ok(balances)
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
fn funded(
    block: &SignedBlock,
    network: NetworkId,
    step: u64,
    parties: &mut Parties,
    balances: &mut Balances,
) -> Result<Option<&'static str>> {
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
            let pocket = if step == 0 {
                "protection lock"
            } else {
                "principal lock"
            };
            balances.transfer(source, pocket, &lock.amount)?;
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
            if output.is_ok() {
                ensure!(
                    balances.get("principal lock") == draw.expected_remaining_amount,
                    "draw did not consume the recorded balance"
                );
                balances.transfer("principal lock", "supplier", &draw.amount)?;
            }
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
            balances.transfer(
                "protection lock",
                "underwriter",
                &release.expected_remaining_amount,
            )?;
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
            balances.transfer(source, to, &transfer.object)?;
        }
    }
    balances.reconcile(step)?;
    Ok(refusal)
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
) -> Result<Vec<Value>> {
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
    let mut verified_rows = Vec::new();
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
        let mut balances = None;
        let mut rows = Vec::new();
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
                        let step = h - (tip - 18);
                        if step == 0 {
                            let opening = opening_mints(anchor.block(), &parties)?;
                            // Only the separate fee denomination moved before
                            // the first lock. Include this starting checkpoint.
                            rows.push(opening.snapshot(h - 1, None));
                            balances = Some(opening);
                        }
                        let cash = balances
                            .as_mut()
                            .ok_or_else(|| eyre!("missing opening balances"))?;
                        let refusal = funded(cut.block(), network, step, &mut parties, cash)
                            .wrap_err_with(|| format!("validator {seat} at height {h}"))?;
                        rows.push(cash.snapshot(h, refusal));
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
        ensure!(
            case != Sample::Funded || rows.len() == 20,
            "incomplete funded history"
        );
        if seat == 0 {
            verified_rows = rows;
        } else {
            ensure!(
                rows == verified_rows,
                "disagreement on sample ledger at validator {seat}"
            );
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
    Ok(verified_rows)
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
    fn i18_replay_reconciles_locks_and_beneficiaries_even_if_supply_is_unchanged() -> Result<()> {
        let mut cash = Balances(BTreeMap::from([
            ("producer", Quantity::from(160_u64)),
            ("costs", Quantity::from(1200_u64)),
            ("lender", Quantity::from(800_u64)),
            ("supplier", Quantity::from(900_u64)),
            ("principal lock", Quantity::from(300_u64)),
            ("protection lock", Quantity::from(200_u64)),
            ("underwriter", Quantity::from(40_u64)),
        ]));
        cash.reconcile(10)?;
        let row = cash.snapshot(13, Some("stale draw"));
        assert_eq!(row["height"].as_u64(), Some(13));
        assert_eq!(row["balances"]["principal lock"].as_str(), Some("300"));
        assert_eq!(row["balances"]["customer"].as_str(), Some("0"));
        assert_eq!(row["refusal"].as_str(), Some("stale draw"));
        let amount = Quantity::from(300_u64);
        assert!(
            cash.transfer("principal lock", "supplier", &Quantity::from(301_u64))
                .is_err()
        );
        cash.reconcile(10)?;
        cash.transfer("principal lock", "supplier", &amount)?;
        assert!(cash.reconcile(10).is_err());
        cash.reconcile(11)?;
        assert!(
            cash.transfer("principal lock", "supplier", &amount)
                .is_err()
        );
        cash.transfer("protection lock", "underwriter", &Quantity::from(200_u64))?;
        cash.reconcile(18)?;
        cash.transfer("underwriter", "producer", &Quantity::from(1_u64))?;
        assert!(cash.reconcile(18).is_err());
        cash.0.insert("producer", Quantity::from(160_u64));
        assert!(cash.reconcile(18).is_err());
        Ok(())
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
