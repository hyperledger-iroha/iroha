//! Exercise the selected Spartan handlers using public originals made for this signed genesis.

use super::super::Fixture;
#[path = "producer.rs"]
mod producer;
use crate::{fee, selection, tip, wait_until};
use eyre::{Result, ensure, eyre};
use iroha::{
    blocking::Client,
    client::{AccountTransactionDraft, FeeQuoteRequest, TransactionWaitOptions},
    data_model::prelude::*,
};
use iroha_core_zk::kagemusha_spartan_native::native::{
    self, AuthenticatedParameters, NativeEngine,
};
use iroha_data_model::{
    asset::{AssetBalancePolicy, AssetBalanceScope, AssetDefinition},
    block::consensus::SumeragiRootScope,
    common::Owned,
    isi::{
        InstructionBox,
        kagemusha_wallet::{
            KagemushaWalletLedgerActionV1 as Action, KagemushaWalletLedgerV1 as Ledger,
            spartan::{
                ActivateKagemushaSpartanV1 as Activate,
                InstallKagemushaSpartanProgramsV1 as Install, UnloadKagemushaSpartanV1 as Unload,
            },
        },
    },
    kagemusha::{
        KagemushaWalletAssetScopeV1, KagemushaWalletPayoutKeyV1, KagemushaWalletPayoutRecordV1,
    },
    nexus::AxtAssetIncarnationV1,
    sumeragi_finality::{
        FinalityValidator, SumeragiCommitVerifierV1, SumeragiFinalityVerifier,
        VerifiedSumeragiBlock, keyed_state::StateKeyV1,
    },
    transaction::{Executable, SignedTransaction, TransactionBuilder},
};
use iroha_executor_data_model::permission::asset_definition::CanManageKagemushaWallet;
use iroha_primitives::numeric::{Numeric, NumericSpec, Quantity};
use norito::json;
use std::{
    fs,
    num::NonZeroU64,
    path::{Path, PathBuf},
    time::Duration,
};

const SCALE: u32 = 2;
const LOAD: u128 = 4;
const PAYOUT: u128 = 3;
const CHARGE: u128 = 1;

fn atomic(units: u128) -> Result<Quantity> {
    Ok(Quantity::from_canonical_numeric(Numeric::new(
        units, SCALE,
    ))?)
}

fn sign_quoted(client: &Client, instruction: InstructionBox) -> Result<SignedTransaction> {
    let mut payload = client
        .account_client()
        .prepare_transaction(AccountTransactionDraft::new(
            vec![instruction],
            fee(),
            iroha_model_base::metadata::Metadata::default(),
        ))?;
    let quote = client.quote_fees(FeeQuoteRequest::AccountSignature { payload: &payload })?;
    ensure!(
        payload
            .fee_payment
            .has_same_payer_and_gas_bound(&quote.intent),
        "quote changed signer or gas bound"
    );
    payload.fee_payment = quote.intent;
    Ok(client.account_client().sign_transaction(payload)?)
}

fn signed_instruction(
    tx: &SignedTransaction,
    network: &iroha_data_model::NetworkId,
    account: &AccountId,
) -> Result<InstructionBox> {
    ensure!(
        tx.authority() == account && tx.network_id() == Some(network),
        "signed original names foreign authority or network"
    );
    let Executable::Instructions(instructions) = tx.instructions() else {
        return Err(eyre!("expected direct instruction"));
    };
    let [isi] = instructions.as_ref() else {
        return Err(eyre!("expected one sole signed instruction"));
    };
    Ok(isi.clone())
}

fn submit(client: &Client, signed: &SignedTransaction) -> Result<u64> {
    let hash = client.submit_transaction(signed)?;
    ensure!(hash == signed.hash(), "returned a different transaction");
    client
        .wait_for_transaction_applied(hash, TransactionWaitOptions::default())?
        .block_height
        .ok_or_else(|| eyre!("missing applied height"))
}

fn submit_all(client: &Client, instructions: Vec<InstructionBox>) -> Result<u64> {
    let hash = client.submit_all(instructions, fee())?;
    client
        .wait_for_transaction_applied(hash, TransactionWaitOptions::default())?
        .block_height
        .ok_or_else(|| eyre!("missing applied height"))
}

struct History {
    root: PathBuf,
    verifier: SumeragiFinalityVerifier,
    cut: Option<VerifiedSumeragiBlock>,
}

impl History {
    fn new(f: &Fixture, root: PathBuf) -> Result<Self> {
        let bundle = f.network.native_genesis_provisioning_bundle()?;
        let manifest = json::from_slice(&bundle.manifest_json)?;
        let genesis = iroha_genesis::validate_prepared_genesis_bundle(
            &bundle.signed_wire,
            &manifest,
            &bundle.public_key,
            bundle.block_hash,
        )?;
        let validators = genesis
            .validator_pops()
            .iter()
            .map(|(key, pop)| FinalityValidator {
                public_key: key.clone(),
                proof_of_possession: pop.clone(),
            })
            .collect();
        let verifier = SumeragiFinalityVerifier::new(
            genesis.block(),
            f.network.chain_id().as_ref(),
            validators,
        )?;
        let verifier = if let Some(previous) = f.finality.borrow().as_ref() {
            ensure!(
                previous.instance() == verifier.instance()
                    && previous.initial_epoch() == verifier.initial_epoch()
                    && previous.chain_id() == verifier.chain_id(),
                "cached finality belongs to a different signed genesis"
            );
            previous.clone()
        } else {
            verifier
        };
        fs::write(root.join("signed-genesis.nrt"), bundle.signed_wire)?;
        fs::write(root.join("genesis.json"), bundle.manifest_json)?;
        fs::create_dir(root.join("finality"))?;
        Ok(Self {
            root,
            verifier,
            cut: None,
        })
    }

    fn capture(&mut self, f: &Fixture, height: u64) -> Result<&VerifiedSumeragiBlock> {
        let previous = self.verifier.authenticated_height().unwrap_or(0);
        ensure!(
            height >= previous && height > 0,
            "out-of-order monetary evidence cut"
        );
        wait_until(
            "four peers at the monetary cut",
            Duration::from_secs(180),
            || {
                Ok(f.network
                    .peers()
                    .iter()
                    .all(|p| tip(&p.client()).is_ok_and(|h| h >= height)))
            },
        )?;
        let client = f.network.client();
        for h in previous + 1..=height {
            let proof = client.client().get_sumeragi_finality_proof(
                NonZeroU64::new(h).unwrap(),
                SumeragiRootScope::Global,
            )?;
            self.cut = Some(self.verifier.verify(&proof)?);
            self.verifier.retain_recent_decisions(3);
            fs::write(
                self.root.join(format!("finality/{h:08}.nrt")),
                norito::encode_canonical(&proof)?,
            )?;
        }
        *f.finality.borrow_mut() = Some(self.verifier.clone());
        self.cut
            .as_ref()
            .ok_or_else(|| eyre!("missing certified tip"))
    }

    fn rows(
        &mut self,
        f: &Fixture,
        height: u64,
        selectors: &[StateKeyV1],
    ) -> Result<Vec<Option<Vec<u8>>>> {
        let cut = self.capture(f, height)?;
        let schema =
            iroha_core::runtime::keyed_state::schema_digest(&selection(&f.network.peers()[0])?)
                .map_err(|e| eyre!(e))?;
        let mut ordered = selectors.to_vec();
        ordered.sort();
        let mut originals = None;
        for peer in f.network.peers() {
            let rows = f
                .runtime
                .block_on(peer.client().account_client().state_rows(height, &ordered))?;
            ensure!(
                rows.height == height
                    && rows.block_hash == cut.header().hash()
                    && rows.schema_hash == schema
                    && rows.rows.len() == selectors.len(),
                "foreign monetary row cut"
            );
            let mut seen = Vec::with_capacity(selectors.len());
            for position in selectors {
                let row = rows
                    .rows
                    .iter()
                    .find(|r| &r.position == position)
                    .ok_or_else(|| eyre!("missing monetary position"))?;
                ensure!(
                    row.witness.verify(
                        &schema,
                        cut.execution().world_state_root.as_ref(),
                        position,
                        row.value.as_deref()
                    ),
                    "monetary State proof failed"
                );
                seen.push(row.value.clone());
            }
            if let Some(previous) = &originals {
                ensure!(&seen == previous, "validators disagree on monetary state");
            }
            originals = Some(seen);
        }
        originals.ok_or_else(|| eyre!("no validator returned monetary state"))
    }
}

fn position(table: &str, key: Vec<u8>) -> StateKeyV1 {
    StateKeyV1 {
        table: table.to_string(),
        key,
    }
}

struct PayoutCheck {
    scheme: [u8; 32],
    payout: KagemushaWalletPayoutKeyV1,
    asset: AssetDefinitionId,
    accounts: [AccountId; 3],
}

impl PayoutCheck {
    fn snapshot(
        &self,
        f: &Fixture,
        history: &mut History,
        height: u64,
        units: [u128; 3],
        expected: Option<KagemushaWalletPayoutRecordV1>,
    ) -> Result<Vec<Option<Vec<u8>>>> {
        let mut positions = vec![position(
            "world.kagemusha_wallet_ledger",
            norito::codec::encode_adaptive(&self.payout.ledger_key(self.scheme)),
        )];
        for account in &self.accounts {
            positions.push(position(
                "world.assets",
                norito::codec::encode_adaptive(&AssetId::of(self.asset.clone(), account.clone())),
            ));
        }
        let rows = history.rows(f, height, &positions)?;
        let record: Option<KagemushaWalletPayoutRecordV1> = rows[0]
            .as_ref()
            .map(|row| -> Result<_> {
                let original: Vec<u8> = norito::codec::decode_adaptive(row)?;
                Ok(norito::decode_canonical_with_limits(
                    &original,
                    norito::canonical_decode_limits(original.len()),
                )?)
            })
            .transpose()?;
        ensure!(
            record == expected,
            "insert-only payout record differs at {height}"
        );
        for (row, expected) in rows[1..].iter().zip(units) {
            let balance = match row {
                Some(value) => norito::codec::decode_adaptive::<Owned<Quantity>>(value)?.0,
                None => Quantity::zero(),
            };
            ensure!(
                balance == atomic(expected)?,
                "unexpected certified reserve or destination balance at {height}"
            );
        }
        Ok(rows)
    }
}

fn original_signer(f: &Fixture, file: &str) -> Result<iroha::config::Config> {
    let directory = iroha_fs::PrivateDirectory::open(&f.citizens)?;
    let bytes = directory.read(
        file,
        iroha_config_base::toml::MAX_TOML_SOURCE_BYTES as usize,
    )?;
    let (conf, _) = iroha::config::Config::load_bytes_with_musubi_publication(
        &directory.path().join(file),
        &bytes,
    )?;
    ensure!(
        conf.network_id == f.network.network_id() && conf.chain == f.network.chain_id(),
        "foreign fixture signer"
    );
    Ok(conf)
}

/// Install, enroll, Load, settle and verify a charged claim and its two replay controls.
pub(super) fn pay_once(f: &Fixture) -> Result<()> {
    let root = f
        .network
        .env_dir()
        .join("spartan-public")
        .join(hex::encode(f.network.network_id().as_bytes()));
    fs::create_dir_all(
        root.parent()
            .ok_or_else(|| eyre!("public exchange parent missing"))?,
    )?;
    fs::create_dir(&root)?;
    let mut history = History::new(f, root.clone())?;
    let native_genesis = SumeragiCommitVerifierV1::new(&history.verifier)?;
    let reserve = original_signer(f, "citizen-02.client.toml")?;
    let relay = original_signer(f, "citizen-03.client.toml")?;
    let asset = AssetDefinitionId::derive_from_components(
        iroha_model_base::domain::DomainId::try_new("wonderland", "universal")?,
        "parliament_spartan".parse()?,
    );
    let network = f.network.network_id();
    let admin = f.network.client();
    let reserve_client = Client::new(reserve.clone())?;
    let relay_client = Client::new(relay.clone())?;
    let producer = producer::LocalWallet::new(network)?;
    let wallet = AccountId::new(producer.account.public_key().clone());
    let wallet_client =
        f.network.peers()[0].client_for(&wallet, producer.account.private_key().clone());
    let beneficiary = producer.beneficiary.clone();
    let distinct = [&wallet, &beneficiary, &reserve.account, &relay.account]
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>();
    ensure!(distinct.len() == 4, "smoke roles must be distinct");
    let scope = iroha_model_base::domain::DomainId::try_new("wonderland", "universal")?;
    let xor = iroha_data_model::parameter::system::SumeragiNposParameters::default()
        .xor_asset_definition_id;
    let setup = submit_all(
        &admin,
        vec![
            Register::account(Account::new(wallet.clone())).into(),
            Register::account(Account::new(beneficiary.clone())).into(),
            Register::asset_definition(AssetDefinition::new(
                asset.clone(),
                "Parliament Spartan smoke",
                NumericSpec::fractional(SCALE),
                AssetBalancePolicy::Global,
                Some(scope),
            ))
            .into(),
            Grant::account_permission(
                CanManageKagemushaWallet {
                    asset_definition: asset.clone(),
                },
                reserve.account.clone(),
            )
            .into(),
            Mint::asset_quantity(atomic(LOAD)?, AssetId::of(asset.clone(), wallet.clone())).into(),
            Transfer::asset_quantity(
                AssetId::of(xor, iroha_test_samples::ALICE_ID.clone()),
                Quantity::from(1000u32),
                wallet.clone(),
            )
            .into(),
        ],
    )?;
    let incarnation_row = history.rows(
        f,
        setup,
        &[position(
            "world.axt_asset_incarnations",
            norito::codec::encode_adaptive(&asset),
        )],
    )?;
    let incarnation: AxtAssetIncarnationV1 = norito::codec::decode_adaptive(
        incarnation_row[0]
            .as_deref()
            .ok_or_else(|| eyre!("missing asset incarnation"))?,
    )?;
    let scope = KagemushaWalletAssetScopeV1::new(asset.clone(), &incarnation, SCALE)?;
    fs::write(
        root.join("asset-scope.nrt"),
        norito::encode_canonical(&scope)?,
    )?;
    let (install, params) = producer.install(scope.asset_digest(), native_genesis, &root)?;
    let scheme = &producer.scheme;
    let register = Ledger::new(
        install.scheme,
        Action::Register {
            scheme: scheme.to_canonical_bytes()?,
            asset: norito::encode_canonical(&scope)?,
            reserve: reserve.account.clone(),
            balance_scope: AssetBalanceScope::Global,
        },
    );
    let registered_at = submit_all(&reserve_client, vec![register.into()])?;
    let installed_at = submit_all(&reserve_client, vec![install.clone().into()])?;
    ensure!(
        installed_at > registered_at,
        "installation must follow reserve consent"
    );
    let installation_rows = history.rows(
        f,
        installed_at,
        &[position(
            "world.kagemusha_spartan_programs",
            norito::codec::encode_adaptive(&install.scheme),
        )],
    )?;
    let installed: Install = norito::codec::decode_adaptive(
        installation_rows[0]
            .as_deref()
            .ok_or_else(|| eyre!("missing registered program set"))?,
    )?;
    ensure!(
        installed == install,
        "installed native program originals differ"
    );
    let (boot, instruction) = producer.activate(&params, &scope, &root)?;
    let activate_tx = sign_quoted(&wallet_client, instruction.into())?;
    fs::write(
        root.join("activate.tx.nrt"),
        norito::encode_canonical(&activate_tx)?,
    )?;
    let active = signed_instruction(&activate_tx, &network, &wallet)?;
    let active = active
        .as_any()
        .downcast_ref::<Activate>()
        .ok_or_else(|| eyre!("expected signed Spartan activation"))?;
    ensure!(
        active.scheme == install.scheme
            && active.manifest_digest == install.manifest_digest
            && active.asset == install.asset,
        "activation for a different installation"
    );
    let activation = submit(&admin, &activate_tx)?;
    history.capture(f, activation)?;
    let request_id = iroha_data_model::kagemusha::kagemusha_wallet_poseidon_bytes_v1(
        u64::from_le_bytes(*b"parlfix1"),
        &[b"first fixture Load".as_slice(), &active.wallet].concat(),
    );
    let load_tx = sign_quoted(
        &wallet_client,
        Ledger::new(
            install.scheme,
            Action::IssueLoad {
                wallet: active.wallet,
                asset: install.asset,
                ordinal: 0,
                request_id,
                amount: LOAD,
                charge: None,
            },
        )
        .into(),
    )?;
    fs::write(
        root.join("load.tx.nrt"),
        norito::encode_canonical(&load_tx)?,
    )?;
    let load = signed_instruction(&load_tx, &network, &wallet)?;
    let ledger = load
        .as_any()
        .downcast_ref::<Ledger>()
        .ok_or_else(|| eyre!("expected ordinary IssueLoad"))?;
    ensure!(
        ledger.scheme == install.scheme
            && matches!(&ledger.action, Action::IssueLoad {wallet,asset,ordinal:0,request_id,amount:LOAD,charge:None}
        if wallet == &active.wallet && asset == &install.asset && *request_id != [0;32]),
        "IssueLoad differs from the enrolled four-unit deposit"
    );
    let loaded_at = submit(&admin, &load_tx)?;
    let cut = history.capture(f, loaded_at)?.clone();
    let mut certified_load = None;
    for peer in f.network.peers() {
        let client = peer.client_for(&wallet, producer.account.private_key().clone());
        let account = iroha::blocking::AccountClient::from_client(client.account_client().clone())?;
        let receipt =
            account
                .kagemusha()
                .load_issuance(&install.scheme, &active.wallet, &request_id)?;
        let finality = account.kagemusha().load_finality(&receipt)?;
        ensure!(
            receipt.ordinal == 0
                && receipt.amount == LOAD
                && receipt.block_height == loaded_at
                && receipt.transaction_hash == *load_tx.hash_as_entrypoint().as_ref()
                && receipt.payer_account_digest
                    == iroha_data_model::kagemusha::kagemusha_wallet_account_digest_v1(&wallet)?,
            "committed load terms or transaction differ"
        );
        finality.verify(&history.verifier, &receipt)?;
        iroha_data_model::isi::kagemusha_wallet::load_finality::verify_finalized_kagemusha_wallet_load_event_v1(
            &cut,&finality.event_proof,network,f.network.chain_id().as_ref(),&receipt)?;
        if let Some((previous, _)) = &certified_load {
            ensure!(
                previous == &receipt,
                "validators returned different Load receipts"
            );
        } else {
            certified_load = Some((receipt, finality));
        }
    }
    let (receipt, finality) = certified_load.ok_or_else(|| eyre!("missing Load receipt"))?;
    fs::write(root.join("load-receipt.nrt"), receipt.to_canonical_bytes()?)?;
    fs::write(
        root.join("load-finality.nrt"),
        finality.to_canonical_bytes()?,
    )?;
    let (claim, conflict) =
        producer.unload_claims(&params, boot, &receipt, &finality, &history.verifier)?;
    fs::write(root.join("charged-unload.claim"), &claim)?;
    fs::write(root.join("conflicting-unload.claim"), &conflict)?;
    let checked = NativeEngine::default()
        .verify_unload_claim(&claim, &params, &install.scheme, &install.asset)
        .map_err(|e| eyre!("invalid charged Unload: {e:?}"))?;
    ensure!(
        checked.amount() == LOAD
            && checked.account_payout() == PAYOUT
            && checked.online_charge() == CHARGE
            && checked.destinations().account == wallet
            && checked.destinations().charge.beneficiary() == Some(&beneficiary),
        "claim settles another amount or destination"
    );
    let payout = KagemushaWalletPayoutKeyV1::Unload(*checked.nullifier());
    let check = PayoutCheck {
        scheme: install.scheme,
        payout,
        asset,
        accounts: [reserve.account, wallet, beneficiary],
    };
    check.snapshot(f, &mut history, loaded_at, [LOAD, 0, 0], None)?;
    let unload = Unload {
        scheme: install.scheme,
        asset: install.asset,
        manifest_digest: install.manifest_digest,
        claim: claim.to_vec(),
    };
    let signed = sign_quoted(&relay_client, unload.clone().into())?;
    fs::write(root.join("paid.tx.nrt"), norito::encode_canonical(&signed)?)?;
    let expected = KagemushaWalletPayoutRecordV1 {
        key: payout,
        amount: LOAD,
        source: *checked.digest(),
        transaction: *signed.hash_as_entrypoint().as_ref(),
    };
    let paid_at = submit(&relay_client, &signed)?;
    let settled_rows = check.snapshot(
        f,
        &mut history,
        paid_at,
        [0, PAYOUT, CHARGE],
        Some(expected),
    )?;
    let replay = relay_client.submit_transaction(&signed);
    let Err(reason) = replay else {
        return Err(eyre!(
            "identical signed payout transaction was admitted again"
        ));
    };
    let refusal = format!("{reason:?}").to_ascii_lowercase();
    ensure!(
        refusal.contains("already_committed")
            || refusal.contains("already committed to the blockchain"),
        "unexpected duplicate refusal {reason:?}"
    );
    let retry = sign_quoted(&relay_client, unload.clone().into())?;
    ensure!(
        retry.hash() != signed.hash(),
        "fresh envelope did not change transaction identity"
    );
    let retried_at = submit(&relay_client, &retry)?;
    let replay_rows = check.snapshot(
        f,
        &mut history,
        retried_at,
        [0, PAYOUT, CHARGE],
        Some(expected),
    )?;
    ensure!(
        settled_rows == replay_rows,
        "a freshly signed exact claim changed the stored payout or a balance byte"
    );
    let conflicting = sign_quoted(
        &relay_client,
        Unload {
            claim: conflict,
            ..unload
        }
        .into(),
    )?;
    let reason = relay_client
        .submit_transaction_and_wait(&conflicting)
        .expect_err("valid conflicting claim must fail");
    let diagnostic = format!("{reason:#}");
    ensure!(
        diagnostic.contains("permanent replay key conflicts"),
        "unexpected conflict outcome: {diagnostic}"
    );
    let final_height = tip(&admin)?;
    let conflict_rows = check.snapshot(
        f,
        &mut history,
        final_height,
        [0, PAYOUT, CHARGE],
        Some(expected),
    )?;
    ensure!(
        conflict_rows == settled_rows,
        "conflict changed the stored payout or a balance byte"
    );
    fs::write(
        root.join("payout-result.json"),
        json::to_vec(
            &norito::json!({"network":(network.to_string()),"setup":setup,"installed":installed_at,"activated":activation,"loaded":loaded_at,"paid":paid_at,"identical_replay":"already_committed","fresh_retry":retried_at,"valid_conflict":"permanent replay key conflicts","after_conflict":final_height,"first_transaction":(signed.hash().to_string()),"second_transaction":(retry.hash().to_string()),"reserve_atomic_units":0,"wallet_atomic_units":3,"charge_atomic_units":1}),
        )?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::Hash;
    use iroha_data_model::NetworkId;

    #[test]
    fn monetary_signature_requires_one_direct_original_on_the_requested_fixture() {
        let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            Hash::new(b"monetary-fixture"),
        ));
        let foreign = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            Hash::new(b"another-fixture"),
        ));
        let key = iroha_crypto::KeyPair::random();
        let account = AccountId::new(key.public_key().clone());
        let log = Log::new(Level::INFO, "disposable monetary package".to_owned());
        let sign = |instructions: Vec<InstructionBox>| {
            TransactionBuilder::new(network, account.clone(), fee())
                .with_instructions(instructions)
                .sign(key.private_key())
        };
        let signed = sign(vec![log.clone().into()]);
        assert!(signed_instruction(&signed, &network, &account).is_ok());
        assert!(signed_instruction(&signed, &foreign, &account).is_err());
        let other = AccountId::new(iroha_crypto::KeyPair::random().public_key().clone());
        assert!(signed_instruction(&signed, &network, &other).is_err());
        assert!(
            signed_instruction(
                &sign(vec![log.clone().into(), log.into()]),
                &network,
                &account
            )
            .is_err()
        );
    }
}
