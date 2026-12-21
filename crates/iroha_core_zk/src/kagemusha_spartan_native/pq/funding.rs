//! Hybrid funding admission. An independent ML-DSA-65 quorum authenticates the
//! same Global execution as native finality. This does not change the enrolled
//! Ed25519 account, the hardware Advance or the recursive Spartan relation.
//! Peers cannot infer the provenance of an earlier Load from a Payment proof.

use crate::{
    kagemusha_spartan_native::{
        FutureRuntime, KagemushaWalletFsV1, KagemushaWalletPlatformV1, PreparedReview,
        ProviderError, custody_archive::storage_error,
    },
    kagemusha_wallet_advance_v1::KagemushaWalletSlotIdV1 as Slot,
    kagemusha_wallet_state_v1 as state,
};
use iroha_crypto::{MerkleProof, PublicKey};
use iroha_data_model::{
    account::AccountId,
    events::EventBox,
    isi::kagemusha_wallet::{
        KagemushaWalletLedgerV1,
        load_finality::{
            verify_finalized_kagemusha_wallet_load_event_v1,
            verify_finalized_kagemusha_wallet_load_v1,
        },
    },
    kagemusha::KagemushaWalletLoadFinalityV1,
    query::CommittedTransaction,
    sumeragi_finality::{
        SumeragiCommitCertificateV1, SumeragiCommitVerifierV1, SumeragiFinalityProof,
        pq::SumeragiPqVerifierV1,
    },
};

/// Untrusted witnesses for one direct IssueLoad in the retained PQ decision.
/// The wallet derives the receipt and the compact certificate from that decision.
#[derive(Clone, Copy)]
pub struct LoadEvidence<'a> {
    /// Original Global proof at the height of the funded receipt.
    pub proof: &'a SumeragiFinalityProof,
    /// Signed transaction, typed execution output and their two inclusion paths.
    pub transaction: &'a CommittedTransaction,
    /// Zero-based index of the direct IssueLoad within this transaction.
    pub instruction_index: usize,
    /// Counted inclusion of the successful Load event in the same execution.
    pub event_proof: &'a MerkleProof<EventBox>,
}

fn invalid(field: &'static str) -> ProviderError {
    ProviderError::Invalid { field }
}

impl LoadEvidence<'_> {
    fn verified_action(
        &self,
        verifier: &SumeragiPqVerifierV1,
        expected_keys: &[PublicKey],
        installed: &SumeragiCommitVerifierV1,
        payer: &AccountId,
        plan: &[u8],
    ) -> Result<Vec<u8>, ProviderError> {
        // The verifier owns quorum geometry, suite, continuity and key transitions.
        // At a boundary keys() still names the incumbent that certified this height.
        if verifier.keys() != expected_keys {
            return Err(invalid("Spartan PQ Load finality roster"));
        }
        if self.event_proof.audit_path().len() > 32
            || self.transaction.entrypoint_proof().audit_path().len() > 32
            || self.transaction.output_proof().audit_path().len() > 32
        {
            return Err(invalid("Spartan PQ Load inclusion depth"));
        }
        let instruction: KagemushaWalletLedgerV1 = norito::decode_canonical_for_admission(
            plan,
            norito::canonical_decode_limits(plan.len()),
        )
        .map_err(|error| {
            storage_error(state::decode_attempt_error(
                error,
                state::Error::Invalid("retained Spartan Load plan"),
            ))
        })?;
        let block = verifier.verify_retained_tip(self.proof).map_err(|error| {
            storage_error(state::finality_read_error(
                error,
                state::Error::Invalid("Spartan PQ Load decision"),
            ))
        })?;
        let load = verify_finalized_kagemusha_wallet_load_v1(
            &block,
            self.transaction,
            installed.network(),
            installed.chain_id(),
            self.instruction_index,
            &instruction,
            payer,
        )
        .map_err(|_| invalid("Spartan PQ Load transaction"))?;
        let receipt = load.receipt();
        verify_finalized_kagemusha_wallet_load_event_v1(
            &block,
            self.event_proof,
            installed.network(),
            installed.chain_id(),
            receipt,
        )
        .map_err(|_| invalid("Spartan PQ Load event"))?;
        let finality = KagemushaWalletLoadFinalityV1 {
            version: 1,
            receipt_digest: receipt
                .receipt_digest()
                .map_err(|_| invalid("Spartan PQ Load receipt digest"))?,
            certificate: SumeragiCommitCertificateV1::from_verified(&block)
                .map_err(|_| invalid("Spartan PQ Load certificate"))?,
            event_proof: self.event_proof.clone(),
        };
        // Same KSO1 action body and replay identity as ordinary Load. The
        // existing owner authenticates this certificate against protected epochs.
        let receipt = receipt
            .to_canonical_bytes()
            .map_err(|_| invalid("Spartan PQ Load receipt"))?;
        let proof = finality
            .to_canonical_bytes()
            .map_err(|_| invalid("Spartan PQ Load finality"))?;
        let mut action = Vec::with_capacity(9 + receipt.len() + proof.len());
        action.push(2);
        for original in [&receipt, &proof] {
            let size = u32::try_from(original.len())
                .map_err(|_| invalid("Spartan PQ Load original length"))?;
            action.extend_from_slice(&size.to_le_bytes());
            action.extend_from_slice(original);
        }
        Ok(action)
    }
}

impl<F: KagemushaWalletFsV1, P: KagemushaWalletPlatformV1 + 'static, S> FutureRuntime<F, P, S> {
    /// Prepare one Load against the protected plan and the admitted account.
    ///
    /// Select `verifier` from independently authenticated genesis and PQ assignments.
    /// Pin `expected_keys` separately from the evidence, in incumbent slot order at
    /// this Load's height. Retain that verified prefix and the exact original proof
    /// for retries. This verifies historical execution, without asserting freshness.
    /// No new plan is reserved and normal Advance and release are still required.
    ///
    /// # Errors
    /// Rejects missing admission or plan, changed roster, unverified execution,
    /// wrong account, network, chain, terms or event and any ordinary Load refusal.
    pub fn prepare_pq_load(
        &mut self,
        slot: &Slot,
        request_id: [u8; 32],
        verifier: &SumeragiPqVerifierV1,
        expected_keys: &[PublicKey],
        evidence: LoadEvidence<'_>,
    ) -> Result<PreparedReview, ProviderError> {
        let payer = self.payout_account(slot)?;
        let plan = self
            .ledger_load_plan(slot, request_id, None)?
            .ok_or_else(|| invalid("missing retained Spartan Load plan"))?;
        let action = evidence.verified_action(
            verifier,
            expected_keys,
            &self.parameters.genesis_commit_verifier(),
            &payer,
            &plan,
        )?;
        self.prepare_wallet_action(slot, &action)
            .map(PreparedReview)
    }
}

#[cfg(test)]
mod tests {
    //! Real native CommitQC and independent ML-DSA-65 votes over supplied
    //! execution rows. These tests cover admission, not World execution.
    use super::*;
    use iroha_crypto::{Algorithm, HashOf, KeyPair, MerkleTree, Signature};
    use iroha_data_model::{
        block::{BlockSignatures, builder::BlockBuilder},
        events::data::{DataEvent, kagemusha::KagemushaLoadCommittedV1},
        isi::kagemusha_wallet::{KagemushaWalletLedgerActionV1, KagemushaWalletLoadReceiptV1},
        kagemusha::kagemusha_wallet_account_digest_v1,
        sumeragi_finality::test_fixtures::NativeFinalityFixture,
        transaction::{
            FeePaymentIntent, TransactionBuilder,
            error::{TransactionLimitError, TransactionRejectionReason},
        },
    };
    use std::time::Duration;

    fn instruction(amount: u128) -> KagemushaWalletLedgerV1 {
        KagemushaWalletLedgerV1::new(
            [1; 32],
            KagemushaWalletLedgerActionV1::IssueLoad {
                wallet: [2; 32],
                asset: [3; 32],
                ordinal: 0,
                request_id: [4; 32],
                amount,
                charge: None,
            },
        )
    }

    #[test]
    fn exact_load_requires_the_independently_pinned_quorum_and_all_three_inclusions() {
        exercise_load(true);
    }

    #[test]
    fn even_a_quorum_and_matching_event_cannot_credit_a_failed_transaction() {
        exercise_load(false);
    }

    fn exercise_load(success: bool) {
        let mut fixture = NativeFinalityFixture::start("spartan-pq-load");
        let installed = SumeragiCommitVerifierV1::new(&fixture.verifier()).unwrap();
        let keys = (21..=24)
            .map(|seed| KeyPair::try_from_seed(vec![seed; 32], Algorithm::MlDsa).unwrap())
            .collect::<Vec<_>>();
        let pins = keys
            .iter()
            .map(|key| key.public_key().clone())
            .collect::<Vec<_>>();
        let mut verifier = SumeragiPqVerifierV1::new(
            fixture.genesis(),
            fixture.network_id(),
            fixture.chain_id(),
            fixture.genesis_proof().committee.clone(),
            pins.clone(),
        )
        .unwrap();
        verifier.verify_genesis(fixture.genesis_proof()).unwrap();

        let signer = KeyPair::try_from_seed(vec![41; 32], Algorithm::Ed25519).unwrap();
        let payer = AccountId::new(signer.public_key().clone());
        let header = fixture.next_header();
        let mut builder = TransactionBuilder::new(
            fixture.network_id(),
            payer.clone(),
            FeePaymentIntent::authority(vec![], None),
        );
        builder.set_creation_time(Duration::from_millis(header.creation_time_ms - 1));
        let plan = norito::encode_canonical(&instruction(100)).unwrap();
        let tx = builder
            .with_instructions([instruction(100)])
            .sign(signer.private_key());
        let receipt = KagemushaWalletLoadReceiptV1 {
            version: 1,
            scheme_id: [1; 32],
            wallet_id: [2; 32],
            asset_digest: [3; 32],
            request_id: [4; 32],
            ordinal: 0,
            amount: 100,
            online_charge: 0,
            charge_quote: [0; 32],
            transaction_hash: *tx.hash().as_ref(),
            block_height: header.height().get(),
            payer_account_digest: kagemusha_wallet_account_digest_v1(&payer).unwrap(),
        };
        let events = [
            KagemushaWalletLoadReceiptV1 {
                amount: 99,
                ..receipt
            },
            receipt,
        ]
        .map(|row| {
            EventBox::Data(
                DataEvent::KagemushaLoadCommitted(
                    KagemushaLoadCommittedV1::from_receipt(&row).unwrap(),
                )
                .into(),
            )
        });
        let tree: MerkleTree<EventBox> = events.iter().map(HashOf::new).collect();
        let mut builder = BlockBuilder::new(header);
        builder.push_transaction(tx);
        let mut block = builder.build(BlockSignatures::default());
        let result = if success {
            Ok(vec![])
        } else {
            Err(TransactionRejectionReason::LimitCheck(
                TransactionLimitError {
                    reason: "rejected Load".into(),
                },
            ))
        };
        NativeFinalityFixture::install_network_results(&mut block, vec![result]);
        let proof = fixture.certify_with_events(block, &events);
        let native = fixture.verifier().verify_retained_decision(&proof).unwrap();
        let block = native.block();
        let entrypoint = block.network_entrypoint_at(0).unwrap().clone();
        let (index, output) = block.network_execution_output_at(0).unwrap();
        let transaction = CommittedTransaction {
            block_hash: block.hash(),
            entrypoint_hash: entrypoint.hash(),
            entrypoint_proof: block.network_input_proof(0).unwrap(),
            entrypoint,
            output_hash: HashOf::new(output),
            output_proof: block.output_proof(index).unwrap(),
            output: output.clone(),
        };
        let path = tree.get_proof(1).unwrap();
        let evidence = LoadEvidence {
            proof: &proof,
            transaction: &transaction,
            instruction_index: 0,
            event_proof: &path,
        };
        let challenge = verifier.challenge(&proof, None).unwrap();
        let votes = keys
            .iter()
            .take(challenge.quorum())
            .enumerate()
            .map(|(i, key)| {
                (
                    u8::try_from(i).unwrap(),
                    Signature::try_new(key.private_key(), challenge.message()).unwrap(),
                )
            })
            .collect::<Vec<_>>();
        let mut altered = votes.clone();
        altered[0].1 = Signature::try_new(keys[0].private_key(), &[0; 48]).unwrap();
        assert!(verifier.verify(&proof, None, &altered).is_err());
        assert!(
            evidence
                .verified_action(&verifier, &pins, &installed, &payer, &plan)
                .is_err()
        );
        verifier.verify(&proof, None, &votes).unwrap();
        let action = evidence.verified_action(&verifier, &pins, &installed, &payer, &plan);
        if !success {
            assert!(matches!(
                action,
                Err(ProviderError::Invalid {
                    field: "Spartan PQ Load transaction"
                })
            ));
            return;
        }

        // The actual bytes given to ordinary preparation must also authenticate
        // under the wallet's independently selected compact finality reader.
        let action = action.unwrap();
        assert_eq!(action[0], 2);
        let (length, rest) = action[1..].split_at(4);
        let (exact_receipt, rest) =
            rest.split_at(u32::from_le_bytes(length.try_into().unwrap()) as usize);
        assert_eq!(exact_receipt, receipt.to_canonical_bytes().unwrap());
        let (length, exact_finality) = rest.split_at(4);
        assert_eq!(
            u32::from_le_bytes(length.try_into().unwrap()) as usize,
            exact_finality.len()
        );
        let compact = KagemushaWalletLoadFinalityV1::decode_canonical(exact_finality).unwrap();
        compact
            .verify_with(&mut installed.clone(), &receipt)
            .unwrap();
        assert_eq!(
            compact.certificate,
            SumeragiCommitCertificateV1::from_proof(&proof).unwrap()
        );
        assert_eq!(compact.event_proof, path);

        let mut wrong_pins = pins.clone();
        wrong_pins.swap(0, 1);
        assert!(
            evidence
                .verified_action(&verifier, &wrong_pins, &installed, &payer, &plan)
                .is_err()
        );
        let other = NativeFinalityFixture::start("foreign-chain");
        let foreign = SumeragiCommitVerifierV1::new(&other.verifier()).unwrap();
        assert!(
            evidence
                .verified_action(&verifier, &pins, &foreign, &payer, &plan)
                .is_err()
        );
        let stranger = AccountId::new(
            KeyPair::try_from_seed(vec![42; 32], Algorithm::Ed25519)
                .unwrap()
                .public_key()
                .clone(),
        );
        assert!(
            evidence
                .verified_action(&verifier, &pins, &installed, &stranger, &plan)
                .is_err()
        );
        let changed = norito::encode_canonical(&instruction(101)).unwrap();
        assert!(
            evidence
                .verified_action(&verifier, &pins, &installed, &payer, &changed)
                .is_err()
        );
        let mut wrong = transaction.clone();
        wrong.block_hash = fixture.genesis().hash();
        let other_path = tree.get_proof(0).unwrap();
        for changed in [
            LoadEvidence {
                proof: fixture.genesis_proof(),
                ..evidence
            },
            LoadEvidence {
                transaction: &wrong,
                ..evidence
            },
            LoadEvidence {
                instruction_index: 1,
                ..evidence
            },
            LoadEvidence {
                event_proof: &other_path,
                ..evidence
            },
        ] {
            assert!(
                changed
                    .verified_action(&verifier, &pins, &installed, &payer, &plan)
                    .is_err()
            );
        }
    }
}
