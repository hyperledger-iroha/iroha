//! Reconcile each registered wallet attempt with the two original certified fee debits.
use super::*;
use iroha::workflow::TransactionIdentityV1;
use iroha_data_model::{
    block::consensus::NexusFeeReceipt,
    isi::private_settlement::RegisterAtomicPrivateSettlementPrepareV1, nexus::FeeDebitSource,
    transaction::Executable,
};

/// Bounded observations from the durable Register step and the SDK-verified Finalize.
pub(super) struct Expected {
    pub register: TransactionIdentityV1,
    pub finalize: HashOf<SignedTransaction>,
    pub sdk_charge: NexusFeeReceipt,
    pub bundle: Hash,
}

#[derive(Clone, Copy)]
enum Phase {
    Register,
    Finalize,
}

fn phase(input: &TransactionEntrypoint, bundle: Hash) -> Option<Phase> {
    let TransactionEntrypoint::External(tx) = input else {
        return None;
    };
    let Executable::Instructions(instructions) = tx.instructions() else {
        return None;
    };
    let [instruction] = instructions.as_ref() else {
        return None;
    };
    let instruction = instruction.as_any();
    if let Some(register) = instruction.downcast_ref::<RegisterAtomicPrivateSettlementPrepareV1>() {
        return (register.barrier.manifest.bundle_id == bundle).then_some(Phase::Register);
    }
    let finalize = instruction.downcast_ref::<FinalizeAtomicPrivateSettlementV1>()?;
    (finalize.commit_bundle.manifest.bundle_id == bundle).then_some(Phase::Finalize)
}

#[derive(Default)]
struct Charges<'a> {
    registered: Option<(HeightContextId, &'a NexusFeeReceipt)>,
    finalized: bool,
}

impl<'a> Charges<'a> {
    fn record(
        &mut self,
        phase: Phase,
        id: HeightContextId,
        charge: &'a NexusFeeReceipt,
        finalized_height: u64,
    ) -> Result<()> {
        match phase {
            Phase::Register => {
                ensure!(
                    self.registered.is_none() && charge.block_height < finalized_height,
                    "duplicate or late Register"
                );
                self.registered = Some((id, charge));
            }
            Phase::Finalize => {
                ensure!(
                    self.registered.is_some()
                        && !self.finalized
                        && charge.block_height == finalized_height,
                    "unexpected Finalize order, count or height"
                );
                self.finalized = true;
            }
        }
        Ok(())
    }
}

impl Expected {
    // The caller has verified a complete native prefix from the signed genesis.
    // Keep only the two charges, never a second copy of the history or the carriers.
    pub(super) fn reconcile(
        &self,
        history: &[iroha_core::sumeragi::certified_chain::CertifiedBlock],
        finalized_height: u64,
    ) -> Result<(HeightContextId, NexusFeeReceipt)> {
        let mut charges = Charges::default();
        for certified in history {
            let committed = certified.committed();
            let block = committed.block();
            for (index, input) in block.network_entrypoints().enumerate() {
                let Some(phase) = phase(input, self.bundle) else {
                    continue;
                };
                let (_, output) = block
                    .network_output_at(u32::try_from(index)?)
                    .ok_or_else(|| eyre!("missing registered carrier output"))?;
                ensure!(
                    output.result.0.is_ok()
                        && certified
                            .commit_qc()
                            .is_some_and(|qc| qc.signers.count_ones() == 3),
                    "registered carrier rejected or missing exact quorum"
                );
                let charge = self.charge(
                    input,
                    phase,
                    committed.height(),
                    output.result.nexus_fee_receipt(),
                )?;
                charges.record(phase, committed.id(), charge, finalized_height)?;
            }
        }
        ensure!(charges.finalized, "missing registered Finalize");
        let (id, fee) = charges
            .registered
            .ok_or_else(|| eyre!("missing original Register"))?;
        Ok((id, fee.clone()))
    }

    fn charge<'a>(
        &self,
        input: &TransactionEntrypoint,
        phase: Phase,
        height: u64,
        fee: Option<&'a NexusFeeReceipt>,
    ) -> Result<&'a NexusFeeReceipt> {
        let TransactionEntrypoint::External(tx) = input else {
            return Err(eyre!("expected external carrier"));
        };
        let fee = fee.ok_or_else(|| eyre!("missing registered carrier charge"))?;
        fee.validate_for_network_input(input, height)
            .map_err(|error| eyre!("{error}"))?;
        tx.verify_signature()
            .map_err(|_| eyre!("invalid registered carrier signature"))?;
        // Register and Finalize are universal coordinator transactions. The signed
        // benchmark topology assigns its sole universal route to lane zero.
        ensure!(
            fee.dataspace_id == DataSpaceId::UNIVERSAL && fee.lane_id == LaneId::new(0),
            "settlement carrier charge did not use the benchmark's universal route"
        );
        let expected: Quantity = NEXUS_FEE_PER_PRIVATE_SETTLEMENT_CARRIER
            .parse()
            .expect("fixture fee");
        ensure!(
            tx.fee_payment_intent() == &bounded_nexus_fee()
                && fee.debit_source == FeeDebitSource::Account(ALICE_ID.clone())
                && fee.fee_asset_id == nexus_fee_asset_definition_id()
                && fee.fee_amount == expected
                && fee.schedule.per_instruction_fee == expected
                && fee.schedule.instruction_count == 1
                && fee.schedule.base_fee.is_zero()
                && fee.schedule.per_byte_fee.is_zero()
                && fee.schedule.per_gas_unit_fee.is_zero(),
            "carrier charge differs from the signed benchmark schedule"
        );
        match phase {
            Phase::Register => ensure!(
                tx.hash().as_ref() == &self.register.signed_transaction_hash
                    && tx.hash_as_entrypoint().as_ref() == &self.register.entrypoint_hash,
                "Register differs from durable wallet identity"
            ),
            Phase::Finalize => ensure!(
                tx.hash() == self.finalize && fee == &self.sdk_charge,
                "Finalize differs from SDK financial evidence"
            ),
        }
        Ok(fee)
    }
}

// Exercise only the signed charge join. These instruction shells never enter consensus
// and make no assertion about the validity of a proof, barrier or commit certificate.
#[test]
fn registered_charges_bind_both_original_carriers_and_the_signed_schedule() -> Result<()> {
    use iroha_data_model::{
        NetworkId,
        block::consensus::{NexusFeeScheduleInputs, NexusFeeSettlementV1},
        nexus::{PrivateSettlementAuthorityCatalogV1, PrivateSettlementPrepareBarrierV1},
        transaction::{TransactionBuilder, fee_metered_bytes},
    };
    let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(hash(21)));
    let manifest = AtomicPrivateSettlementV1::new(
        ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        network,
        hash(1),
        10,
        80,
        ALICE_ID.clone(),
        None,
        bounded_nexus_fee(),
        hash(2),
        hash(3),
        0,
        Vec::new(),
    );
    let bundle = manifest.bundle_id;
    let authority_catalog = PrivateSettlementAuthorityCatalogV1 {
        rosters: Vec::new(),
        leg_roster_indices: Vec::new(),
    };
    let register =
        RegisterAtomicPrivateSettlementPrepareV1::new(PrivateSettlementPrepareBarrierV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            manifest: manifest.clone(),
            authority_catalog: authority_catalog.clone(),
            deltas: Vec::new(),
            prepare_certificates: Vec::new(),
            prepared_bundle_digest: hash(4),
        });
    let finalize = FinalizeAtomicPrivateSettlementV1::new(PrivateSettlementCommitBundleV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        manifest,
        authority_catalog,
        legs: Vec::new(),
    });
    let sign = |instruction: InstructionBox, height| {
        let mut builder = TransactionBuilder::new(network, ALICE_ID.clone(), bounded_nexus_fee())
            .with_instructions([instruction]);
        builder.set_creation_time(Duration::from_millis(height));
        let signed = builder.sign(ALICE_KEYPAIR.private_key());
        let bytes = fee_metered_bytes(&signed).unwrap();
        let id = TransactionIdentityV1 {
            signed_transaction_hash: *signed.hash().as_ref(),
            entrypoint_hash: *signed.hash_as_entrypoint().as_ref(),
        };
        let input = TransactionEntrypoint::External(signed);
        let fee: Quantity = NEXUS_FEE_PER_PRIVATE_SETTLEMENT_CARRIER.parse().unwrap();
        let charge = NexusFeeReceipt {
            version: NexusFeeReceipt::VERSION,
            source_id: *Hash::from(input.hash()).as_ref(),
            dataspace_id: DataSpaceId::new(0),
            lane_id: LaneId::new(0),
            block_height: height,
            debit_source: FeeDebitSource::Account(ALICE_ID.clone()),
            fee_asset_id: nexus_fee_asset_definition_id(),
            program_revision: None,
            lease_id: None,
            fee_amount: fee.clone(),
            settlement: NexusFeeSettlementV1::Burn,
            schedule: NexusFeeScheduleInputs {
                tx_bytes_len: u64::try_from(bytes).unwrap(),
                instruction_count: 1,
                gas_used: 0,
                base_fee: Quantity::zero(),
                per_byte_fee: Quantity::zero(),
                per_instruction_fee: fee,
                per_gas_unit_fee: Quantity::zero(),
            },
        };
        (input, id, charge)
    };
    let (reg, identity, first) = sign(register.into(), 11);
    let (fin, _, last) = sign(finalize.into(), 12);
    let TransactionEntrypoint::External(signed) = &fin else {
        unreachable!()
    };
    let mut expected = Expected {
        register: identity,
        finalize: signed.hash(),
        sdk_charge: last.clone(),
        bundle,
    };
    let context = HeightContextId(HashOf::from_untyped_unchecked(hash(23)));
    let mut charges = Charges::default();
    assert!(expected.reconcile(&[], 12).is_err());
    assert!(phase(&reg, hash(9)).is_none());
    let register = phase(&reg, bundle).unwrap();
    let finalize = phase(&fin, bundle).unwrap();
    assert!(charges.record(finalize, context, &last, 12).is_err());
    assert!(charges.record(register, context, &first, 11).is_err());
    charges.record(
        register,
        context,
        expected.charge(&reg, register, 11, Some(&first))?,
        12,
    )?;
    assert!(charges.record(register, context, &first, 12).is_err());
    charges.record(
        finalize,
        context,
        expected.charge(&fin, finalize, 12, Some(&last))?,
        12,
    )?;
    assert!(charges.finalized);
    assert!(charges.record(finalize, context, &last, 12).is_err());
    assert!(expected.charge(&reg, register, 11, None).is_err());
    assert!(expected.charge(&fin, finalize, 12, None).is_err());
    assert!(expected.charge(&reg, register, 11, Some(&last)).is_err());
    assert!(expected.charge(&fin, finalize, 11, Some(&last)).is_err());
    // A balanced but different schedule passes generic receipt validation.
    let mut changed = first.clone();
    changed.schedule.base_fee = changed.fee_amount.clone();
    changed.schedule.per_instruction_fee = Quantity::zero();
    assert!(changed.validate_for_network_input(&reg, 11).is_ok());
    assert!(expected.charge(&reg, register, 11, Some(&changed)).is_err());
    // The generic charge validator does not have the signed fixture topology.
    // Agreement between peers or with the SDK cannot replace that independent check.
    for (input, stage, receipt) in [(&reg, register, &first), (&fin, finalize, &last)] {
        for wrong_lane in [true, false] {
            let mut wrong = receipt.clone();
            if wrong_lane {
                wrong.lane_id = LaneId::new(1);
            } else {
                wrong.dataspace_id = DataSpaceId::new(1);
            }
            assert!(
                wrong
                    .validate_for_network_input(input, receipt.block_height)
                    .is_ok()
            );
            expected.sdk_charge = wrong.clone();
            assert!(
                expected
                    .charge(input, stage, receipt.block_height, Some(&wrong))
                    .is_err()
            );
        }
    }
    expected.sdk_charge = last.clone();
    expected.register.signed_transaction_hash[0] ^= 1;
    assert!(expected.charge(&reg, register, 11, Some(&first)).is_err());
    expected.register = identity;
    expected.register.entrypoint_hash[0] ^= 1;
    assert!(expected.charge(&reg, register, 11, Some(&first)).is_err());
    expected.sdk_charge.lane_id = LaneId::new(2);
    assert!(expected.charge(&fin, finalize, 12, Some(&last)).is_err());
    Ok(())
}
