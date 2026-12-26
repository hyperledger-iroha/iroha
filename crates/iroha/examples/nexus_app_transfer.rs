//! Minimal Nexus App Facade transfer recipe with fake wallet/Torii dependencies.
use iroha::{
    crypto::{Algorithm, Hash, HashOf, KeyPair, Signature},
    data_model::{
        asset::AssetDefinitionId,
        block::BlockHeader,
        prelude::{AccountId, AssetId, NetworkId, Quantity},
        transaction::{FeePaymentIntent, SignedTransaction, TransactionPayload},
    },
    nexus_app::{
        NexusAppClient, NexusAppConfig, NexusAppError, NexusApprovedAccount, NexusConnectOptions,
        NexusConnectSession, NexusConnectTransport, NexusFinalizeOptions, NexusSignableTransaction,
        NexusToriiSubmitter, NexusTransferInput, NexusTransferReceipt, NexusWalletSignature,
    },
};
use iroha_model_base::chain::ChainId;
use iroha_model_base::metadata::Metadata;
use std::{error::Error, num::NonZeroU32, time::Duration};
#[derive(Clone)]
struct DemoConnectTransport {
    key_pair: KeyPair,
}
impl NexusConnectTransport for DemoConnectTransport {
    fn start_connect(
        &self,
        _config: &NexusAppConfig,
        options: NexusConnectOptions,
    ) -> Result<NexusConnectSession, NexusAppError> {
        let sid = options.sid.unwrap_or_else(|| "sid-demo-1".to_owned());
        Ok(NexusConnectSession {
            sid: sid.clone(),
            wallet_launch_uri: format!("iroha://connect?sid={sid}&role=wallet"),
            app_launch_uri: None,
            token_app: Some("demo-app-token".to_owned()),
            token_wallet: Some("demo-wallet-token".to_owned()),
            token_management: Some("demo-management-token".to_owned()),
            token_relay: Some("demo-relay-token".to_owned()),
            approved_account: None,
            signing_public_key: None,
        })
    }
    fn await_approval(
        &self,
        _session: &NexusConnectSession,
    ) -> Result<NexusApprovedAccount, NexusAppError> {
        Ok(NexusApprovedAccount {
            account_id: AccountId::new(self.key_pair.public_key().clone()),
            signing_public_key: self.key_pair.public_key().clone(),
        })
    }
    fn request_signature(
        &self,
        _session: &NexusConnectSession,
        signable: &NexusSignableTransaction,
    ) -> Result<NexusWalletSignature, NexusAppError> {
        let payload_hash = hex::decode(&signable.payload_hash_hex)
            .map_err(|err| NexusAppError::InvalidSignature(err.to_string()))?;
        if payload_hash.len() != Hash::LENGTH {
            return Err(NexusAppError::InvalidSignature(format!(
                "payload hash must be {} bytes, got {}",
                Hash::LENGTH,
                payload_hash.len()
            )));
        }
        let signature = Signature::try_new(self.key_pair.private_key(), &payload_hash)
            .map_err(|err| NexusAppError::InvalidSignature(err.to_string()))?;
        Ok(NexusWalletSignature {
            algorithm: signable.signature_algorithm,
            signature: signature.payload().to_vec(),
        })
    }
}
#[derive(Clone)]
struct DemoToriiSubmitter;
impl NexusToriiSubmitter for DemoToriiSubmitter {
    fn quote_fee_payment(
        &self,
        payload: &TransactionPayload,
    ) -> Result<FeePaymentIntent, NexusAppError> {
        Ok(payload.fee_payment.clone())
    }
    fn submit_and_wait(
        &self,
        transaction: &SignedTransaction,
        _options: NexusFinalizeOptions,
    ) -> Result<NexusTransferReceipt, NexusAppError> {
        let hash_hex = hex::encode(transaction.hash().as_ref());
        Ok(NexusTransferReceipt {
            signed_transaction: transaction.clone(),
            signed_transaction_hash_hex: hash_hex,
            status: None,
        })
    }
}
fn transfer_input(authority: AccountId) -> NexusTransferInput {
    let asset_definition = AssetDefinitionId::from_uuid_bytes([
        0x7e, 0xad, 0x8e, 0xf0, 0x22, 0x22, 0x42, 0x22, 0x82, 0x22, 0x22, 0x22, 0x22, 0x22, 0x22,
        0x22,
    ])
    .expect("demo asset definition UUID is valid");
    NexusTransferInput {
        source_asset_id: AssetId::new(asset_definition, authority.clone()),
        quantity: "12.34".parse::<Quantity>().expect("quantity"),
        destination_account_id: authority.clone(),
        authority: Some(authority),
        metadata: Metadata::default(),
        fee_payment: FeePaymentIntent::authority(Vec::new(), None),
        creation_time_ms: Some(1_700_000_000_000),
        ttl: Some(Duration::from_secs(30)),
        nonce: Some(NonZeroU32::new(7).expect("non-zero nonce")),
    }
}
fn demo_wallet_key_pair() -> Result<KeyPair, iroha::crypto::Error> {
    KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
}
fn demo_network_id() -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
        Hash::prehashed([0xA5; 32]),
    ))
}
fn main() -> Result<(), Box<dyn Error>> {
    let key_pair = demo_wallet_key_pair()?;
    let account_id = AccountId::new(key_pair.public_key().clone());
    let client = NexusAppClient::new(
        NexusAppConfig {
            authority: Some(account_id.clone()),
            ..NexusAppConfig::new(ChainId::from("test-chain"), demo_network_id())
        },
        DemoConnectTransport { key_pair },
        DemoToriiSubmitter,
    );
    let mut session = client.start_connect(NexusConnectOptions {
        sid: Some("sid-demo-1".to_owned()),
        node: None,
    })?;
    let approved = client.await_approval(&mut session)?;
    let receipt = client.transfer_with_wallet(
        &session,
        transfer_input(approved.account_id),
        NexusFinalizeOptions::default(),
    )?;
    println!("wallet URI: {}", session.wallet_launch_uri);
    println!(
        "signed transaction hash: {}",
        receipt.signed_transaction_hash_hex
    );
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn demo_transfer_uses_the_session_approved_key() {
        main().expect("the wallet-approved session provides the transfer key");
    }
    #[test]
    fn demo_wallet_key_pair_uses_checked_ed25519_generation() {
        let key_pair = demo_wallet_key_pair().expect("checked demo wallet key generation");
        assert_eq!(
            key_pair
                .public_key()
                .try_algorithm()
                .expect("generated public key algorithm"),
            Algorithm::Ed25519
        );
    }
    #[test]
    fn demo_connect_transport_uses_checked_wallet_signing() {
        let (key_pair, client, session, signable) = demo_signing_context();
        let wallet_signature = client
            .request_signature(&session, &signable)
            .expect("checked wallet signing should succeed");
        assert_eq!(wallet_signature.algorithm, signable.signature_algorithm);
        let payload_hash =
            hex::decode(&signable.payload_hash_hex).expect("payload hash hex should decode");
        Signature::try_from_bytes(&wallet_signature.signature)
            .expect("demo wallet signature is non-empty and nonzero")
            .verify(key_pair.public_key(), &payload_hash)
            .expect("checked demo wallet signature should verify");
    }
    #[test]
    fn demo_connect_transport_rejects_non_hex_payload_hash() {
        let (_key_pair, client, session, mut signable) = demo_signing_context();
        signable.payload_hash_hex = "not-a-hex-payload-hash".to_owned();
        let err = client
            .request_signature(&session, &signable)
            .expect_err("non-hex payload hash must be rejected");
        assert_eq!(err.code(), "invalid_signature");
        assert!(
            matches!(err, NexusAppError::InvalidSignature(_)),
            "unexpected error: {err:?}"
        );
    }
    #[test]
    fn demo_connect_transport_rejects_wrong_length_payload_hash() {
        let (_key_pair, client, session, signable) = demo_signing_context();
        for (label, payload_hash_hex) in [
            ("empty", String::new()),
            ("short", "ab".repeat(Hash::LENGTH - 1)),
            ("long", "ab".repeat(Hash::LENGTH + 1)),
        ] {
            let mut mutated = signable.clone();
            mutated.payload_hash_hex = payload_hash_hex;
            let err = match client.request_signature(&session, &mutated) {
                Ok(_) => panic!("{label} payload hash must be rejected"),
                Err(err) => err,
            };
            let NexusAppError::InvalidSignature(message) = err else {
                panic!("{label} payload hash returned unexpected error: {err:?}");
            };
            assert!(
                message.contains("payload hash must be 32 bytes"),
                "{label} payload hash returned unexpected message: {message}"
            );
        }
    }
    fn demo_signing_context() -> (
        KeyPair,
        NexusAppClient<DemoConnectTransport, DemoToriiSubmitter>,
        NexusConnectSession,
        NexusSignableTransaction,
    ) {
        let key_pair = KeyPair::try_from_seed(vec![0x42; 32], Algorithm::Ed25519)
            .expect("seeded demo wallet key should derive");
        let account_id = AccountId::new(key_pair.public_key().clone());
        let client = NexusAppClient::new(
            NexusAppConfig {
                authority: Some(account_id.clone()),
                // Standalone drafts do not receive the approved Connect session.
                signing_public_key: Some(key_pair.public_key().clone()),
                ..NexusAppConfig::new(ChainId::from("test-chain"), demo_network_id())
            },
            DemoConnectTransport {
                key_pair: key_pair.clone(),
            },
            DemoToriiSubmitter,
        );
        let mut session = client
            .start_connect(NexusConnectOptions {
                sid: Some("sid-demo-checked-signing".to_owned()),
                node: None,
            })
            .expect("start demo connect session");
        let approved = client
            .await_approval(&mut session)
            .expect("approve demo account");
        let draft = client
            .build_transfer_draft(transfer_input(approved.account_id))
            .expect("build demo transfer draft");
        (key_pair, client, session, draft.signable)
    }
}
