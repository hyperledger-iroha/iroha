//! Project a settled fee onto a single payer movement in the account feed.
use super::AccountHistoryProjection;
use iroha_data_model::{
    block::consensus::NexusFeeReceipt, nexus::FeeDebitSource, transaction::TransactionEntrypoint,
};
use norito::json::Value;

/// Choose the first matching index before pagination, filtering or reversal.
/// A missing execution receipt, sponsor vault or recipient has no account debit.
/// Signed limits are never a source of settled amounts.
pub(super) fn account_fee_row(
    input: &TransactionEntrypoint,
    height: u64,
    receipt: Option<&NexusFeeReceipt>,
    account: &str,
    movements: &[AccountHistoryProjection],
) -> Result<Option<(usize, Value)>, String> {
    let Some(receipt) = receipt else {
        return Ok(None);
    };
    let FeeDebitSource::Account(payer) = &receipt.debit_source else {
        return Ok(None);
    };
    if payer.to_string() != account {
        return Ok(None);
    }
    let asset = receipt.fee_asset_id.to_string();
    let Some(index) = movements.iter().position(|row| {
        row.account_id == account
            && matches!(row.direction.as_str(), "outgoing" | "self")
            && row.history_type == "TRANSFER"
            && row.asset_definition_id.as_deref() == Some(asset.as_str())
    }) else {
        return Ok(None);
    };
    receipt.validate_for_network_input(input, height)?;
    let value = norito::json::to_value(receipt).map_err(|error| error.to_string())?;
    Ok(Some((index, value)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
    use iroha_data_model::{
        NetworkId,
        account::AccountId,
        asset::AssetDefinitionId,
        block::{
            BlockHeader,
            consensus::{NexusFeeScheduleInputs, NexusFeeSettlementV1},
        },
        transaction::{FeeChargeKind, FeeChargeLimit, FeePaymentIntent, TransactionBuilder},
    };
    use iroha_model_base::topology::{DataSpaceId, LaneId};
    use iroha_primitives::numeric::Quantity;

    #[test]
    fn account_history_binds_one_actual_debit_to_its_entrypoint_and_block() {
        let key = KeyPair::from_seed(vec![41; 32], Algorithm::Ed25519);
        let payer = AccountId::new(key.public_key().clone());
        let account = payer.to_string();
        let asset: AssetDefinitionId = "66owaQmAQMuHxPzxUN3bqZ6FJfDa".parse().unwrap();
        let network = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
            Hash::new(b"history fee fixture"),
        ));
        let intent = FeePaymentIntent::authority(
            vec![FeeChargeLimit::new(
                FeeChargeKind::Nexus,
                asset.clone(),
                Quantity::from(10_u32),
            )],
            None,
        );
        let mut builder = TransactionBuilder::new(network, payer.clone(), intent);
        builder.set_creation_time(std::time::Duration::from_millis(123));
        let signed = builder.sign(key.private_key());
        let payload_only = norito::canonical_frame_len(signed.payload()).unwrap() as u64;
        let bytes = iroha_data_model::transaction::fee_metered_bytes(&signed).unwrap() as u64;
        let input = TransactionEntrypoint::External(signed);
        let mut receipt = NexusFeeReceipt {
            version: NexusFeeReceipt::VERSION,
            source_id: *Hash::from(input.hash()).as_ref(),
            dataspace_id: DataSpaceId::new(7),
            lane_id: LaneId::new(1),
            block_height: 42,
            debit_source: FeeDebitSource::Account(payer),
            fee_asset_id: asset.clone(),
            program_revision: None,
            lease_id: None,
            fee_amount: Quantity::from(2_u32),
            settlement: NexusFeeSettlementV1::Burn,
            schedule: NexusFeeScheduleInputs {
                tx_bytes_len: bytes,
                instruction_count: 0,
                gas_used: 0,
                base_fee: Quantity::from(2_u32),
                per_byte_fee: Quantity::zero(),
                per_instruction_fee: Quantity::zero(),
                per_gas_unit_fee: Quantity::zero(),
            },
        };
        let outgoing = AccountHistoryProjection {
            account_id: account.clone(),
            direction: "outgoing".into(),
            history_type: "TRANSFER".into(),
            asset_definition_id: Some(asset.to_string()),
            ..Default::default()
        };
        let incoming = AccountHistoryProjection {
            direction: "incoming".into(),
            ..outgoing.clone()
        };
        let own = AccountHistoryProjection {
            direction: "self".into(),
            ..outgoing.clone()
        };
        assert_eq!(
            account_fee_row(&input, 42, Some(&receipt), &account, &[own])
                .unwrap()
                .unwrap()
                .0,
            0
        );
        let rows = [incoming, outgoing.clone(), outgoing];
        let project = |receipt, height| account_fee_row(&input, height, receipt, &account, &rows);
        assert!(project(None, 42).unwrap().is_none());
        assert!(
            account_fee_row(&input, 42, Some(&receipt), &account, &rows[..1])
                .unwrap()
                .is_none()
        );
        assert!(
            account_fee_row(&input, 42, Some(&receipt), "different", &rows)
                .unwrap()
                .is_none()
        );
        let (index, value) = project(Some(&receipt), 42).unwrap().unwrap();
        assert_eq!(index, 1);
        assert_eq!(value["fee_amount"].as_str(), Some("2"));
        assert_eq!(
            value["fee_asset_id"].as_str(),
            Some(asset.to_string().as_str())
        );
        assert_eq!(value["debit_source"]["kind"].as_str(), Some("account"));
        assert_eq!(
            value["debit_source"]["value"].as_str(),
            Some(account.as_str())
        );
        let expected_id = hex::encode_upper(receipt.source_id);
        assert_eq!(value["source_id"].as_str(), Some(expected_id.as_str()));
        assert!(project(Some(&receipt), 43).is_err());
        // Omitting the carried authority witness undercounts the signed input.
        let mut underbilled = receipt.clone();
        underbilled.schedule.tx_bytes_len = payload_only;
        assert!(project(Some(&underbilled), 42).is_err());
        receipt.source_id[0] ^= 1;
        assert!(account_fee_row(&input, 42, Some(&receipt), &account, &rows).is_err());
    }
}
