//! Native custody of a positive received output and its advancing membership path.

use super::*;
use crate::privacy_engines::{
    ivm_private_note::{IVM_PRIVATE_HYBRID_VIEW_SECRET_BYTES_V1, decrypt_profiled_hybrid_note_v1},
    proof_managed_accumulator::{PrivateSettlementFundingPathV1, verify_proof_managed_path_v1},
};
use iroha_data_model::privacy::PrivacyRootV1;
use sha3::digest::{ExtendableOutput as _, Update as _, XofReader as _};
use shake::Shake256;

type Error = AtomicPrivateSettlementPreparationErrorV1;

// The ciphertext owner must authenticate these bytes before invoking the decoder.
#[derive(Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::atomic_private_settlement::wallet::StoredReceivedNoteV1")]
struct StoredReceivedNote {
    network: NetworkId,
    pool: PrivacyPoolIdV1,
    opening: PrivateSettlementAuditNoteOpeningV1,
    input: StoredInput,
}

/// Owner-only spendable note. Decryption and membership do not by themselves establish
/// finality or current unspent status. The wallet must verify the receipt and pool cut.
/// This type exposes no spending credential or authentication path.
pub struct AtomicPrivateSettlementReceivedNoteV1 {
    network: NetworkId,
    pool: PrivacyPoolIdV1,
    opening: PrivateSettlementAuditNoteOpeningV1,
    input: AtomicPrivateSettlementInputSecretV1,
    nullifier: PrivacyNullifierV1,
}

impl AtomicPrivateSettlementReceivedNoteV1 {
    /// Authenticate one matched output and its path at append. A zero cover is
    /// authenticated identically but returns `None` and creates no spendable state.
    /// # Errors
    /// Wrong pool, ciphertext, view or spending key, commitment or membership.
    pub fn decrypt(
        network_id: NetworkId,
        pool_id: PrivacyPoolIdV1,
        output: &PrivacyEncryptedOutputV1,
        view_secret: &[u8; IVM_PRIVATE_HYBRID_VIEW_SECRET_BYTES_V1],
        spending_secret: &[u8; 32],
        path: &PrivateSettlementFundingPathV1,
    ) -> Result<Option<Self>, Error> {
        // Receipt verification authenticates the proved output commitments. As in
        // input preparation, only the input selector matters for recomputing one
        // from the exact decrypted memo, including when its value is zero.
        let profile =
            PrivateNoteRelationProfileV1::exact_three_output_balanced([[1; 32]; 3], [1; 32]);
        let note = decrypt_profiled_hybrid_note_v1(
            pool_id,
            atomic_private_settlement_program_id_v1()?,
            output.commitment,
            output,
            view_secret,
            profile,
        )
        .map_err(|_| Error::Binding)?;
        if derive_note_authority_v1(spending_secret).map_err(|_| Error::Binding)?
            != *note.spending_authority()
            || *note.memo_digest() == [0; 32]
        {
            return Err(Error::Binding);
        }
        verify_proof_managed_path_v1(
            namespace(pool_id)?,
            output.commitment,
            path.position,
            &path.path,
            u64::from(path.position) + 1,
            path.root,
        )?;
        if note.value() == 0 {
            return Ok(None);
        }
        let opening = PrivateSettlementAuditNoteOpeningV1 {
            active: true,
            commitment: output.commitment,
            value: note.value(),
            spending_authority: *note.spending_authority(),
            rho: *note.rho(),
            blinding: *note.blinding(),
            memo_digest: *note.memo_digest(),
            dummy_domain: None,
        };
        let input =
            AtomicPrivateSettlementInputSecretV1::new(*spending_secret, path.position, &path.path)?;
        Self::from_positive(network_id, pool_id, opening, input).map(Some)
    }

    fn from_positive(
        network: NetworkId,
        pool: PrivacyPoolIdV1,
        mut opening: PrivateSettlementAuditNoteOpeningV1,
        input: AtomicPrivateSettlementInputSecretV1,
    ) -> Result<Self, Error> {
        let commitment = opening.commitment;
        prepare_atomic_private_settlement_funding_note_v1(&mut opening)?;
        if pool.is_zero()
            || opening.commitment != commitment
            || opening.memo_digest == [0; 32]
            || derive_note_authority_v1(&input.spending_secret).map_err(|_| Error::Binding)?
                != opening.spending_authority
        {
            return Err(Error::Binding);
        }
        let nullifier = derive_note_nullifier_for_namespace_v1(
            pool,
            atomic_private_settlement_program_id_v1()?,
            &input.spending_secret,
            &opening.rho,
            commitment,
        )
        .map_err(|_| Error::Binding)?;
        Ok(Self {
            network,
            pool,
            opening,
            input,
            nullifier,
        })
    }

    /// The commitment in the verified output.
    #[must_use]
    pub fn commitment(&self) -> PrivacyCommitmentV1 {
        self.opening.commitment
    }

    /// Stable pool nullifier for local spent checks. Keep the linkage private.
    #[must_use]
    pub fn nullifier(&self) -> PrivacyNullifierV1 {
        self.nullifier
    }

    /// Private value for local selection and conservation checks.
    #[must_use]
    pub fn value(&self) -> u128 {
        self.opening.value
    }

    /// Leaf offset within the authenticated ordered history.
    #[must_use]
    pub fn position(&self) -> u32 {
        self.input.leaf_position
    }

    /// The same exclusion identifier as an authorized reservation of this note.
    /// # Errors
    /// Native program binding or canonical encoding failure.
    pub fn input_id(&self) -> Result<Hash, Error> {
        Self::input_id_for(self.network, self.pool, self.commitment())
    }

    /// Locate a received record by public commitment without opening unrelated
    /// notes. The identifier does not establish membership or spending authority.
    /// # Errors
    /// Native program binding or canonical encoding failure.
    pub fn input_id_for(
        network: NetworkId,
        pool: PrivacyPoolIdV1,
        commitment: PrivacyCommitmentV1,
    ) -> Result<Hash, Error> {
        note_id(network, pool, commitment)
    }

    /// Apply one later leaf to this note's path. Verify against the full cut
    /// before retaining the updated path.
    /// # Errors
    /// The appended leaf does not follow the received note.
    pub fn update_prior_path(
        &mut self,
        path: &PrivateSettlementFundingPathV1,
    ) -> Result<(), Error> {
        path.update_prior_path(self.position(), &mut self.input.authentication_path)?;
        Ok(())
    }

    /// Recheck the path against a verified pool checkpoint.
    /// # Errors
    /// Wrong network, pool, size, position, path or root.
    pub fn verify_membership(
        &self,
        network_id: NetworkId,
        pool_id: PrivacyPoolIdV1,
        tree_size: u64,
        root: PrivacyRootV1,
    ) -> Result<(), Error> {
        if self.network != network_id || self.pool != pool_id {
            return Err(Error::Binding);
        }
        verify_proof_managed_path_v1(
            namespace(pool_id)?,
            self.commitment(),
            self.position(),
            &self.input.authentication_path,
            tree_size,
            root,
        )?;
        Ok(())
    }

    /// Encode exclusively for immediate authenticated encryption in wallet custody.
    /// The returned buffer includes the spending secret and is wiped on drop.
    /// # Errors
    /// Canonical encoding or native custody bound failure.
    pub fn encode_secret(&self) -> Result<Zeroizing<Vec<u8>>, Error> {
        let stored = StoredReceivedNote {
            network: self.network,
            pool: self.pool,
            opening: self.opening.clone(),
            input: StoredInput::from_input(&self.input),
        };
        let bytes = Zeroizing::new(norito::encode_canonical(&stored).map_err(|_| Error::Encoding)?);
        if bytes.len() > ATOMIC_PRIVATE_SETTLEMENT_RESERVATION_MAX_BYTES_V1 {
            return Err(Error::Encoding);
        }
        Ok(bytes)
    }

    /// Reopen one authenticated wallet record and rederive its commitment,
    /// spending authority and nullifier. Check membership against the verified cut separately.
    /// # Errors
    /// Malformed, oversized, nonpositive or substituted native material.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "Consume and wipe the original plaintext on every path."
    )]
    pub fn decode_secret(material: Zeroizing<Vec<u8>>) -> Result<Self, Error> {
        if material.is_empty()
            || material.len() > ATOMIC_PRIVATE_SETTLEMENT_RESERVATION_MAX_BYTES_V1
        {
            return Err(Error::Encoding);
        }
        let stored: StoredReceivedNote = norito::decode_canonical_with_limits(
            &material,
            norito::canonical_decode_limits(material.len()),
        )
        .map_err(|_| Error::Encoding)?;
        Self::from_positive(
            stored.network,
            stored.pool,
            stored.opening,
            stored.input.open()?,
        )
    }

    /// Spend this positive note with a bundle-specific virtual second input.
    /// The callback supplies business terms, output openings and controller signatures.
    /// It receives the two audit openings and nullifiers, never the input credentials
    /// or paths. The wallet must reserve the result before starting proof work.
    /// # Errors
    /// Invalid intent, wrong pool, changed inputs, unbalanced values or invalid signatures.
    pub fn authorize<E: From<AtomicPrivateSettlementPreparationErrorV1>>(
        self,
        intent: &PrivateSettlementProofIntentV1,
        ordinal: u8,
        sign: impl FnOnce(
            Vec<PrivateSettlementAuditNoteOpeningV1>,
            [PrivacyNullifierV1; PRIVATE_SETTLEMENT_INPUT_SLOTS_V1],
        ) -> Result<PrivateSettlementAuditPlaintextV1, E>,
    ) -> Result<AtomicPrivateSettlementAuthorizedWalletLegV1, E> {
        intent.validate().map_err(|_| Error::Binding)?;
        if self.network != intent.network_id
            || intent
                .legs
                .get(usize::from(ordinal))
                .is_none_or(|leg| leg.pool_id != self.pool)
        {
            return Err(Error::Binding.into());
        }
        // Fixed-width, domain-separated expansion. Repeating an identical wallet
        // reservation reproduces its original dummy. A new intent, leg or note
        // changes every field, including its independent spending credential.
        let mut xof = Shake256::default();
        xof.update(b"iroha:private-settlement:received-note:virtual-input:v1\0");
        xof.update(&self.input.spending_secret);
        xof.update(self.commitment().as_bytes());
        xof.update(intent.bundle_id.as_ref());
        xof.update(&[ordinal, 1]);
        let mut reader = xof.finalize_xof();
        let mut field = || {
            let mut bytes = [0; 32];
            reader.read(&mut bytes);
            bytes
        };
        let secrets = Zeroizing::new([self.input.spending_secret, field()]);
        let dummy = PrivateSettlementAuditNoteOpeningV1 {
            active: false,
            commitment: PrivacyCommitmentV1::new([0; 32]),
            value: 0,
            spending_authority: derive_note_authority_v1(&secrets[1])
                .map_err(|_| Error::Binding)?,
            rho: field(),
            blinding: field(),
            memo_digest: [0; 32],
            dummy_domain: Some(Hash::prehashed(field())),
        };
        // Both positions must be distinct, even though membership is gated
        // by positive value. No actual sibling note is consumed.
        let dummy_path = Zeroizing::new(core::array::from_fn(|_| field()));
        let dummy_input =
            AtomicPrivateSettlementInputSecretV1::new(secrets[1], self.position() ^ 1, &dummy_path)
                .map_err(Error::from)?;
        let mut openings = vec![self.opening, dummy];
        let nullifiers = prepare_atomic_private_settlement_authorization_inputs_v1(
            intent,
            ordinal,
            &mut openings,
            &secrets,
        )?;
        if nullifiers[0] != self.nullifier {
            return Err(Error::Binding.into());
        }
        let plaintext = sign(openings.clone(), nullifiers)?;
        if plaintext.account_batch.is_some() || plaintext.inputs != openings {
            return Err(Error::Binding.into());
        }
        let authorized =
            AtomicPrivateSettlementAuthorizedWalletLegV1::new(plaintext, [self.input, dummy_input]);
        inspect(intent, ordinal, &authorized)?;
        Ok(authorized)
    }
}

fn namespace(pool_id: PrivacyPoolIdV1) -> Result<PrivacyRuntimeNamespaceV1, Error> {
    Ok(PrivacyRuntimeNamespaceV1::new(
        PrivacyRuntimeProtocolIdV1::IrohaIvmPrivateNoteStarkV1,
        PrivacyNamespaceScopeV1::PoolProgram(PrivacyPoolProgramNamespaceV1 {
            pool_id,
            program_id: atomic_private_settlement_program_id_v1()?,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::{AtomicPrivateSettlementReceivedNoteV1 as Received, *};
    use crate::privacy_engines::{
        atomic_private_settlement::test_fixtures::{
            aps_sidecar_material_fixture_v1, authorize_output_view_keys, authorize_payer_inputs,
            network,
        },
        ivm_private_note::ivm_private_hybrid_recipient_public_key_v1,
        proof_managed_accumulator::{
            append_proof_managed_commitments_v1, build_proof_managed_frontier_v1,
            private_settlement_funding_path_v1,
        },
    };

    #[test]
    fn received_outputs_authenticate_every_role_and_advance_paths_across_subtrees() {
        let fixture = aps_sidecar_material_fixture_v1();
        let delta = &fixture.sidecar.payload.delta;
        let chain = fixture.sidecar.manifest.network_id;
        let pool = delta.pool_id;
        let ns = namespace(pool).unwrap();
        let mut frontier = build_proof_managed_frontier_v1(
            ns,
            &[
                PrivacyCommitmentV1::new([7; 32]),
                PrivacyCommitmentV1::new([8; 32]),
            ],
        )
        .unwrap();
        let mut owned = Vec::<Received>::new();
        for (index, output) in delta.encrypted_outputs.iter().enumerate() {
            let mut path = private_settlement_funding_path_v1(
                ns,
                frontier.tree_size,
                frontier.leaf,
                &frontier.ommers,
                frontier.root,
                output.commitment,
            )
            .unwrap();
            let slot = u8::try_from(index).unwrap();
            let view = [0xa1 + slot; 64];
            let spending = [0x91 + slot; 32];
            let open = |output: &PrivacyEncryptedOutputV1,
                        view: &[u8; 64],
                        spending: &[u8; 32],
                        path: &PrivateSettlementFundingPathV1| {
                Received::decrypt(chain, pool, output, view, spending, path)
            };
            assert!(open(output, &[0x77; 64], &spending, &path).is_err());
            assert!(open(output, &view, &[0x77; 32], &path).is_err());
            let mut damaged = output.clone();
            *damaged.ciphertext.last_mut().unwrap() ^= 1;
            assert!(open(&damaged, &view, &spending, &path).is_err());
            path.path[0][0] ^= 1;
            assert!(open(output, &view, &spending, &path).is_err());
            path.path[0][0] ^= 1;
            for existing in &mut owned {
                existing.update_prior_path(&path).unwrap();
            }
            let opened = open(output, &view, &spending, &path).unwrap();
            let expected = &fixture.plaintext.outputs[index].note;
            assert!(opened.is_some() == expected.active);
            if let Some(mut received) = opened {
                assert!(received.value() == expected.value);
                assert!(received.commitment() == output.commitment);
                assert_eq!(
                    received.input_id().unwrap(),
                    Received::input_id_for(chain, pool, output.commitment).unwrap()
                );
                assert!(received.position() == path.position);
                assert!(received.update_prior_path(&path).is_err());
                assert!(
                    received
                        .verify_membership(network(99), pool, frontier.tree_size + 1, path.root)
                        .is_err()
                );
                assert!(
                    received
                        .verify_membership(chain, pool, frontier.tree_size, path.root)
                        .is_err()
                );
                assert!(
                    received
                        .verify_membership(chain, pool, frontier.tree_size + 1, frontier.root)
                        .is_err()
                );
                let mut bytes = received.encode_secret().unwrap();
                bytes.pop();
                assert!(Received::decode_secret(bytes).is_err());
                let restored = Received::decode_secret(received.encode_secret().unwrap()).unwrap();
                assert!(restored.nullifier() == received.nullifier());
                assert!(restored.opening == *expected);
                owned.push(restored);
            }
            frontier = append_proof_managed_commitments_v1(
                ns,
                frontier.tree_size,
                frontier.leaf,
                &frontier.ommers,
                frontier.root,
                &[output.commitment],
            )
            .unwrap();
            for existing in &owned {
                existing
                    .verify_membership(chain, pool, frontier.tree_size, frontier.root)
                    .unwrap();
            }
        }
        assert!(owned.len() == 2);
    }

    #[test]
    fn restored_received_input_preserves_exclusion_and_refreshes_only_the_virtual_slot() {
        let fixture = aps_sidecar_material_fixture_v1();
        let pool = fixture.plaintext.pool_id;
        let ns = namespace(pool).unwrap();
        let output = &fixture.sidecar.payload.delta.encrypted_outputs[0];
        let frontier =
            build_proof_managed_frontier_v1(ns, &[PrivacyCommitmentV1::new([1; 32])]).unwrap();
        let path = private_settlement_funding_path_v1(
            ns,
            frontier.tree_size,
            frontier.leaf,
            &frontier.ommers,
            frontier.root,
            output.commitment,
        )
        .unwrap();
        let received = Received::decrypt(
            fixture.plaintext.network_id,
            pool,
            output,
            &[0xa1; 64],
            &[0x91; 32],
            &path,
        )
        .unwrap()
        .unwrap();
        let id = received.input_id().unwrap();
        let spent = received.nullifier();
        let bytes = received.encode_secret().unwrap();
        drop(received);
        let mut intent = fixture.sidecar.manifest.proof_intent();
        let open = || Received::decode_secret(Zeroizing::new(bytes.to_vec())).unwrap();
        let sign = |intent: &PrivateSettlementProofIntentV1,
                    inputs,
                    nullifiers: [PrivacyNullifierV1; 2]| {
            let accounts = &fixture.accounts;
            let mut second = fixture.plaintext.clone();
            second.bundle_id = intent.bundle_id;
            second.inputs = inputs;
            second.payer = fixture.plaintext.recipient.clone();
            second.recipient = fixture.plaintext.payer.clone();
            second.amount = second.inputs[0].value - second.sponsor_reimbursement_amount;
            second.outputs[0].note.value = second.amount;
            for (index, output) in second.outputs.iter_mut().enumerate() {
                let slot = u8::try_from(index).unwrap();
                output.recipient_view_key =
                    ivm_private_hybrid_recipient_public_key_v1(&[0xb1 + slot; 64]).unwrap();
                output.note.rho[0] ^= 1;
            }
            authorize_payer_inputs(&mut second, &nullifiers, &accounts.recipient);
            authorize_output_view_keys(
                &mut second,
                [&accounts.payer, &accounts.recipient, &accounts.sponsor],
            );
            second
        };
        assert!(
            open()
                .authorize::<Error>(&intent, 1, |_, _| panic!("wrong pool reached signing"))
                .is_err()
        );
        assert!(
            open()
                .authorize::<Error>(&intent, 0, |inputs, nullifiers| {
                    let mut changed = sign(&intent, inputs, nullifiers);
                    changed.inputs[0].blinding[0] ^= 1;
                    Ok(changed)
                })
                .is_err()
        );
        assert!(
            open()
                .authorize::<Error>(&intent, 0, |inputs, nullifiers| {
                    let mut changed = sign(&intent, inputs, nullifiers);
                    changed.amount += 1;
                    changed.outputs[0].note.value += 1;
                    Ok(changed)
                })
                .is_err()
        );
        let mut dummies = Vec::new();
        for advance in [true, false, true] {
            if advance {
                intent.material.authority_context_height += 1;
                intent.bundle_id = intent.computed_bundle_id().unwrap();
            }
            let authorized = open()
                .authorize::<Error>(&intent, 0, |inputs, nullifiers| {
                    Ok(sign(&intent, inputs, nullifiers))
                })
                .unwrap();
            let inspection = inspect(&intent, 0, &authorized).unwrap();
            assert!(inspection.input_ids == [id]);
            assert!(inspection.nullifiers[0] == spent);
            assert!(authorized.plaintext.inputs[0] == fixture.plaintext.outputs[0].note);
            assert!(authorized.plaintext.inputs[1].value == 0);
            assert!(authorized.inputs[0].leaf_position != authorized.inputs[1].leaf_position);
            dummies.push(inspection.nullifiers[1]);
        }
        assert!(dummies[0] == dummies[1]);
        assert!(dummies[1] != dummies[2]);
    }
}
