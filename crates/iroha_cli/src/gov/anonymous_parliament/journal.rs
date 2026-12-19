//! Retain one exact signed transaction for each citizen action. An exclusive dispatch
//! marker is durable before the POST. A restarted driver reconciles the recorded hash.

use std::{
    io::ErrorKind,
    num::NonZeroU64,
    time::{SystemTime, UNIX_EPOCH},
};

use eyre::{Result, WrapErr as _, ensure, eyre};
use iroha::{
    blocking::Client,
    data_model::{
        account::AccountId,
        block::consensus::SumeragiRootScope,
        isi::InstructionBox,
        transaction::{Executable, FeePaymentIntent, SignedTransaction},
    },
};
use iroha_fs::{PrivateDirectory, PublishMode};
use iroha_model_base::metadata::Metadata;
use iroha_version::codec::DecodeVersioned as _;
use sha2::{Digest as _, Sha256};

use crate::quote_and_sign_transaction;

const WIRE_LIMIT: usize = 2 * 1024 * 1024;

/// Scope identical actions (such as endorsing one finding) to their signing citizen.
pub(super) fn account_directory(
    root: &PrivateDirectory,
    account: &AccountId,
) -> Result<PrivateDirectory> {
    let name = hex::encode(Sha256::digest(norito::to_bytes(account)?));
    Ok(root.ensure_child(name)?)
}

fn action_key(instruction: &InstructionBox) -> Result<String> {
    Ok(hex::encode(Sha256::digest(norito::to_bytes(instruction)?)))
}

/// Install a record durably. Only the publisher may dispatch a newly marked hash.
fn publish(directory: &PrivateDirectory, name: &str, bytes: &[u8]) -> Result<bool> {
    let won = match directory.write_atomic(name, bytes, PublishMode::CreateNew) {
        Ok(()) => true,
        Err(e) if e.kind() == ErrorKind::AlreadyExists => false,
        Err(e) => return Err(e.into()),
    };
    directory.sync()?;
    Ok(won)
}

/// Reconcile the exact hash, including the crash window between the dispatch marker
/// and the POST. An absent transaction can be replaced once its signed lifetime is
/// behind the committed tip and a subsequent status read still finds no transaction.
pub(super) fn submit(
    client: &Client,
    directory: &PrivateDirectory,
    instruction: InstructionBox,
    fee: FeePaymentIntent,
    metadata: Metadata,
) -> Result<()> {
    // The caller scopes this directory to the account and sortition generation.
    let prefix = action_key(&instruction)?;
    let account = client.account_client();
    let executable = Executable::Instructions(vec![instruction].into());
    for generation in 0_u64.. {
        let name = format!("{prefix}-{generation}.nrt");
        if directory.read_optional(&name, WIRE_LIMIT)?.is_none() {
            let (tx, _) = quote_and_sign_transaction(
                client,
                executable.clone(),
                fee.clone(),
                metadata.clone(),
            )?;
            let bytes = tx.encode_wire_v1()?;
            ensure!(
                bytes.len() <= WIRE_LIMIT,
                "signed Parliament action exceeds journal bound"
            );
            publish(directory, &name, &bytes)?;
        }
        let bytes = directory.read(&name, WIRE_LIMIT)?;
        let tx = SignedTransaction::decode_all_versioned(&bytes)?;
        tx.verify_signature()?;
        ensure!(
            tx.authority() == account.authority()
                && tx.network_id() == Some(account.network_id())
                && tx.instructions() == &executable
                && tx.metadata() == &metadata
                && tx.encode_wire_v1()?.as_slice() == bytes.as_slice(),
            "retained Parliament transaction does not match this action"
        );
        let marker = format!("{prefix}-{generation}.sent");
        let hash = tx.hash();
        let expiry = tx
            .creation_time()
            .checked_add(
                tx.time_to_live()
                    .ok_or_else(|| eyre!("retained transaction has no TTL"))?,
            )
            .ok_or_else(|| eyre!("transaction expiry overflow"))?;
        let expired = SystemTime::now().duration_since(UNIX_EPOCH)? > expiry;
        let sent = directory.read_optional(&marker, 32)?;
        if sent.is_none() && !expired {
            ensure!(
                fee.has_same_payer_and_gas_bound(tx.fee_payment_intent()),
                "retained Parliament transaction uses a different fee payer, sponsor revision or gas bound"
            );
        }
        if sent.is_none() && publish(directory, &marker, hash.as_ref())? && !expired {
            client.submit_transaction_and_wait(&tx).wrap_err_with(|| {
                format!("recover Parliament action {hash} by restarting drive")
            })?;
            return Ok(());
        }
        ensure!(
            directory.read(&marker, 32)?.as_slice() == hash.as_ref(),
            "dispatch marker identifies a different transaction"
        );
        let lookup = || client.client().get_transaction_status_response_global(hash);
        if let Some(status) = lookup()? {
            ensure!(
                status.scope == "global" && status.hash == hex::encode(hash.as_ref()),
                "status does not identify the retained Parliament transaction"
            );
            if status.status.kind == "Expired" && status.resolved_from == "state" {
                continue;
            }
            client.wait_for_transaction_applied(hash, Default::default())?;
            return Ok(());
        }
        if expired {
            let height = NonZeroU64::new(client.status().get()?.blocks)
                .ok_or_else(|| eyre!("no committed block for expiry check"))?;
            let proof = client
                .client()
                .get_sumeragi_finality_proof(height, SumeragiRootScope::Global)?;
            if proof.block_header.creation_time() > expiry {
                if lookup()?.is_none() {
                    continue;
                }
            } else {
                // A crash before dispatch on an idle chain leaves its governance clock
                // behind the expired envelope. One ordinary pulse advances that clock.
                super::keepalive::pulse(client, fee.clone(), Metadata::default())?;
            }
        }
        // Return to the reducer so it can see independent progress, expiry, or a
        // terminal attempt even if this transaction never reached a peer.
        std::thread::sleep(std::time::Duration::from_secs(1));
        return Ok(());
    }
    Err(eyre!("exhausted Parliament transaction generations"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha::data_model::{
        isi::Log, level::Level, nexus::FeeSponsorProgramId, transaction::TransactionBuilder,
    };

    #[test]
    fn restart_before_dispatch_checks_the_selected_fee_payer() -> Result<()> {
        let config = crate::fallback_config();
        let instruction = Log::new(Level::INFO, "prepared action".to_owned());
        let key = action_key(&instruction.clone().into())?;
        let mut tx = TransactionBuilder::new(
            config.network_id,
            config.account.clone(),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([instruction.clone()]);
        tx.set_ttl(std::time::Duration::from_secs(600));
        let tx = tx.try_sign(config.key_pair.private_key())?;
        let temp = tempfile::tempdir()?;
        let dir = PrivateDirectory::open_or_create(temp.path().join("journal"))?;
        publish(&dir, &format!("{key}-0.nrt"), &tx.encode_wire_v1()?)?;
        let sponsor = FeeSponsorProgramId::new(config.account.clone(), "governance".parse()?);
        let err = submit(
            &Client::new(config)?,
            &dir,
            instruction.into(),
            FeePaymentIntent::sponsor(sponsor, 1, Vec::new(), None),
            Metadata::default(),
        )
        .expect_err("an unsent authority-paid transaction needs its original payer selection");
        assert!(err.to_string().contains("different fee payer"));
        assert!(dir.read_optional(format!("{key}-0.sent"), 32)?.is_none());
        Ok(())
    }

    #[test]
    fn different_instructions_have_different_durable_keys() {
        let make = |s: &str| InstructionBox::from(Log::new(Level::INFO, s.to_owned()));
        assert_eq!(
            action_key(&make("a")).unwrap(),
            action_key(&make("a")).unwrap()
        );
        assert_ne!(
            action_key(&make("a")).unwrap(),
            action_key(&make("b")).unwrap()
        );
    }

    #[test]
    fn only_one_process_wins_dispatch_across_reopens() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("journal");
        let dir = PrivateDirectory::open_or_create(&path).unwrap();
        assert!(publish(&dir, "dispatch", b"first").unwrap());
        drop(dir);
        let dir = PrivateDirectory::open(&path).unwrap();
        assert!(!publish(&dir, "dispatch", b"second").unwrap());
        assert_eq!(dir.read("dispatch", 5).unwrap().as_slice(), b"first");
    }

    #[test]
    fn endorsements_share_a_journal_only_for_the_same_citizen() {
        let temp = tempfile::tempdir().unwrap();
        let root = PrivateDirectory::open_or_create(temp.path().join("attempt")).unwrap();
        let alice = account_directory(&root, &iroha_test_samples::ALICE_ID).unwrap();
        let bob = account_directory(&root, &iroha_test_samples::BOB_ID).unwrap();
        assert!(publish(&alice, "endorse", b"alice").unwrap());
        assert!(publish(&bob, "endorse", b"bob").unwrap());
        let alice_again = account_directory(&root, &iroha_test_samples::ALICE_ID).unwrap();
        assert!(!publish(&alice_again, "endorse", b"again").unwrap());
    }
}
