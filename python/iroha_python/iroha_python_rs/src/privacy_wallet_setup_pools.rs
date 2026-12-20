//! Closed public selections for the three proof-managed bootstrap variants.
//! Never manufacture outputs or a public root from a pool label.
use super::{INVALID, Result};
use iroha_core_privacy::privacy_engines::proof_managed_pool_initial_root_v1;
use iroha_data_model::{
    asset::AssetBalanceScope,
    isi::{InstructionBox, privacy::BootstrapPrivacyProofManagedPoolV1},
    prelude::AssetDefinitionId,
    privacy::{
        PrivacyCommitmentV1, PrivacyFcmpOutputTupleV1, PrivacyFcmpPoolBootstrapV1,
        PrivacyIvmPrivateNotePoolBootstrapV1, PrivacyPoolIdV1, PrivacyPqMaspPoolBootstrapV1,
        PrivacyProgramIdV1, PrivacyProofManagedPoolBootstrapV1 as Bootstrap,
        PrivacyRuntimeProtocolIdV1 as Protocol,
    },
};
use norito::json::{Map, Value};

fn text<'a>(params: &'a Map, key: &str) -> Result<&'a str> {
    params.get(key).and_then(Value::as_str).ok_or(INVALID)
}

fn fixed(raw: &str) -> Result<[u8; 32]> {
    let mut bytes = [0; 32];
    hex::decode_to_slice(raw, &mut bytes).map_err(|_| INVALID)?;
    if hex::encode(bytes) != raw || bytes == [0; 32] {
        return Err(INVALID);
    }
    Ok(bytes)
}

fn items<'a>(params: &'a Map, key: &str) -> Result<&'a [Value]> {
    params
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .ok_or(INVALID)
}

fn notes(params: &Map) -> Result<Vec<PrivacyCommitmentV1>> {
    items(params, "initial_note_commitments_hex")?
        .iter()
        .map(|value| {
            Ok(PrivacyCommitmentV1::new(fixed(
                value.as_str().ok_or(INVALID)?,
            )?))
        })
        .collect()
}

fn output(value: &Value) -> Result<PrivacyFcmpOutputTupleV1> {
    let row = value
        .as_object()
        .filter(|item| item.len() == 3)
        .ok_or(INVALID)?;
    Ok(PrivacyFcmpOutputTupleV1 {
        output_key: fixed(text(row, "output_key_hex")?)?,
        linking_tag_generator: fixed(text(row, "linking_tag_generator_hex")?)?,
        amount_commitment: fixed(text(row, "amount_commitment_hex")?)?,
    })
}

pub(super) fn build(protocol: &str, params: &Map, prefix: u16) -> Result<InstructionBox> {
    let pool_id = PrivacyPoolIdV1::new(fixed(text(params, "pool_id_hex")?)?);
    let asset = text(params, "asset")?;
    let asset_definition_id =
        AssetDefinitionId::parse_address_literal(asset).map_err(|_| INVALID)?;
    if asset_definition_id.to_string() != asset {
        return Err(INVALID);
    }
    let bootstrap =
        if protocol == Protocol::MoneroFcmpPlusPlusV1.canonical_label() && params.len() == 3 {
            Bootstrap::MoneroFcmpPlusPlusV1(PrivacyFcmpPoolBootstrapV1 {
                pool_id,
                asset_definition_id,
                initial_outputs: items(params, "initial_outputs")?
                    .iter()
                    .map(output)
                    .collect::<Result<_>>()?,
            })
        } else if protocol == Protocol::PqMaspStarkV1.canonical_label() && params.len() == 3 {
            Bootstrap::PqMaspStarkV1(PrivacyPqMaspPoolBootstrapV1 {
                pool_id,
                asset_definition_id,
                initial_note_commitments: notes(params)?,
            })
        } else if protocol == Protocol::IrohaIvmPrivateNoteStarkV1.canonical_label()
            && params.len() == 5
        {
            let reserve_account = crate::parse_selected_account_id_native(
                text(params, "reserve_account")?,
                "reserve_account",
                prefix,
            )
            .map_err(|_| INVALID)?;
            Bootstrap::IrohaIvmPrivateNoteStarkV1(PrivacyIvmPrivateNotePoolBootstrapV1 {
                pool_id,
                asset_definition_id,
                public_balance_scope: AssetBalanceScope::Global,
                reserve_account,
                program_id: PrivacyProgramIdV1::new(fixed(text(params, "program_id_hex")?)?),
                initial_note_commitments: notes(params)?,
            })
        } else {
            return Err(INVALID);
        };
    // The model checks order and uniqueness by protocol. The engine additionally
    // checks curve encodings and builds the actual initial frontier.
    bootstrap.validate().map_err(|_| INVALID)?;
    proof_managed_pool_initial_root_v1(&bootstrap).map_err(|_| INVALID)?;
    Ok(BootstrapPrivacyProofManagedPoolV1::new(bootstrap).into())
}
