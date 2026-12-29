//! The institution of a wallet, its approval, its receipts, and the contracts that may read a UID
//! rule.
//!
//! Every account moves, in the paths too. Nothing here approves anything: a link without an
//! approval of its owner stays without one.
use super::{Addresses, Checked, canonical, digest, native, party, require_path};
use iroha_crypto::Hash;
use iroha_data_model::{
    NetworkId,
    account::{AccountController, AccountId},
    asset::{
        AssetDefinitionId,
        fi_link::{
            AssetFiLinkAttestationV1, AssetFiLinkV1, AssetFiTransferControllerV1,
            AssetFiTransferReceiptV1, AssetFiV1,
        },
        uid::AssetUidPolicyReaderV1,
    },
    isi::{InstructionBox, asset_fi::TransferToLinkedFiV1},
    nexus::AxtAssetIncarnationV1,
    smart_contract::ContractAddress,
};
use iroha_model_base::state_path::StatePath;
use iroha_primitives::numeric::Quantity;

pub(super) const READER: &str = "asset_uid_reader_v1";
pub(super) const LINK: &str = "asset_fi_link_v1";
pub(super) const RECEIPT: &str = "sc/native/asset_fi_transfer_receipt_v1/";

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::asset::fi_link::AssetFiV1")]
pub(super) struct Fi {
    pub(super) asset_definition_id: AssetDefinitionId,
    pub(super) fi_account_id: AccountController,
    pub(super) revision: u64,
    pub(super) enabled: bool,
}

impl Fi {
    /// The digest in the original path, and the record with its new ID.
    pub(super) fn moved(self, addresses: &Addresses) -> Checked<(String, AssetFiV1)> {
        let (before, fi_account_id) = party(&self.fi_account_id, addresses)?;
        let record = AssetFiV1 {
            asset_definition_id: self.asset_definition_id,
            fi_account_id,
            revision: self.revision,
            enabled: self.enabled,
        };
        Ok((before, record))
    }
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::asset::fi_link::AssetFiLinkAttestationV1")]
pub(super) struct Attestation {
    pub(super) asset_definition_id: AssetDefinitionId,
    pub(super) account_id: AccountController,
    pub(super) fi_account_id: AccountController,
    pub(super) reference_digest: [u8; 32],
    pub(super) revision: u64,
    pub(super) enabled: bool,
}

impl Attestation {
    /// The two digests in the original path, and the record with its new IDs.
    pub(super) fn moved(
        self,
        addresses: &Addresses,
    ) -> Checked<([String; 2], AssetFiLinkAttestationV1)> {
        let (wallet, account_id) = party(&self.account_id, addresses)?;
        let (bank, fi_account_id) = party(&self.fi_account_id, addresses)?;
        let record = AssetFiLinkAttestationV1 {
            asset_definition_id: self.asset_definition_id,
            account_id,
            fi_account_id,
            reference_digest: self.reference_digest,
            revision: self.revision,
            enabled: self.enabled,
        };
        Ok(([wallet, bank], record))
    }
}

/// The approval of the owner. The contract that may use it is named by its address and stays.
#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::asset::fi_link::AssetFiLinkV1")]
struct Link {
    asset_definition_id: AssetDefinitionId,
    account_id: AccountController,
    fi_account_id: AccountController,
    reference_digest: [u8; 32],
    fi_revision: u64,
    attestation_revision: u64,
    revision: u64,
    enabled: bool,
    controller: Option<ContractAddress>,
    waterfall: bool,
    reverse_waterfall: bool,
}

impl Link {
    fn moved(self, addresses: &Addresses) -> Checked<(String, AssetFiLinkV1)> {
        let (before, account_id) = party(&self.account_id, addresses)?;
        let (_, fi_account_id) = party(&self.fi_account_id, addresses)?;
        let record = AssetFiLinkV1 {
            asset_definition_id: self.asset_definition_id,
            account_id,
            fi_account_id,
            reference_digest: self.reference_digest,
            fi_revision: self.fi_revision,
            attestation_revision: self.attestation_revision,
            revision: self.revision,
            enabled: self.enabled,
            controller: self.controller,
            waterfall: self.waterfall,
            reverse_waterfall: self.reverse_waterfall,
        };
        Ok((before, record))
    }
}

/// The order that a receipt is about.
#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::isi::asset_fi::TransferToLinkedFiV1")]
struct Order {
    asset_definition_id: AssetDefinitionId,
    account_id: AccountController,
    amount: Quantity,
    expected_link_revision: u64,
    expected_policy_revision: u64,
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::asset::fi_link::AssetFiTransferControllerV1")]
struct Frame {
    address: ContractAddress,
    subject: AccountController,
    entrypoint: String,
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::asset::fi_link::AssetFiTransferReceiptV1")]
struct Receipt {
    asset_incarnation: AxtAssetIncarnationV1,
    network: NetworkId,
    execution_call_hash: Hash,
    instruction_hash: Hash,
    instruction: Order,
    authority: AccountController,
    controller: Option<Frame>,
    fi: Fi,
    attestation: Attestation,
    link: Link,
    uid: [u8; 32],
    uid_policy_revision: u64,
    uid_policy_hash: Hash,
    execution_height: u64,
    execution_time_ms: u64,
    transcript_index: u64,
}

/// A contract that may read the UID rule of an asset. The path has the digest of the contract's
/// own account, and the row has the address of the contract, so only the path moves.
pub(super) fn reader(
    path: &StatePath,
    bytes: Vec<u8>,
    addresses: &Addresses,
) -> Checked<(String, Vec<u8>)> {
    let row: AssetUidPolicyReaderV1 = canonical(&bytes, 1623)?;
    let def = digest(&row.asset_definition_id.to_string());
    let new = row.controller.subject_id().to_string();
    let (old, _) = addresses
        .iter()
        .find(|(_, id)| **id == new)
        .ok_or(1623u32)?;
    require_path(path, &format!("{READER}/{def}/{}", digest(old)))?;
    if row.revision == 0 {
        return Err(1623);
    }
    Ok((format!("{READER}/{def}/{}", digest(&new)), bytes))
}

/// The approval of a wallet's owner. The third answer is the institution that it names, by the
/// digest of the asset.
pub(super) fn link(
    path: &StatePath,
    bytes: &[u8],
    addresses: &Addresses,
) -> Checked<(String, Vec<u8>, (String, AccountId))> {
    let old: Link = canonical(bytes, 1624)?;
    let def = digest(&old.asset_definition_id.to_string());
    let (before, link) = old.moved(addresses)?;
    require_path(path, &format!("{LINK}/{def}/{before}"))?;
    if link.revision == 0 || link.account_id == link.fi_account_id {
        return Err(1624);
    }
    Ok((
        format!("{LINK}/{def}/{}", digest(&link.account_id.to_string())),
        native(&link)?,
        (def, link.fi_account_id),
    ))
}

/// The record of one transfer to an institution.
///
/// This release makes the digest of the instruction again when it opens the State, so it follows
/// the new instruction. The digest of the UID rule and the call of the original network are
/// facts about that network, and nobody makes them again.
pub(super) fn receipt(
    path: &StatePath,
    bytes: &[u8],
    addresses: &Addresses,
) -> Checked<(String, Vec<u8>)> {
    let old: Receipt = canonical(bytes, 1625)?;
    let def = digest(&old.instruction.asset_definition_id.to_string());
    let (before, account_id) = party(&old.instruction.account_id, addresses)?;
    let occurrence = format!(
        "{}/{}",
        hex::encode(old.execution_call_hash.as_ref()),
        old.transcript_index
    );
    require_path(path, &format!("{RECEIPT}{def}/{before}/{occurrence}"))?;
    let wallet = digest(&account_id.to_string());
    let instruction = TransferToLinkedFiV1 {
        asset_definition_id: old.instruction.asset_definition_id,
        account_id,
        amount: old.instruction.amount,
        expected_link_revision: old.instruction.expected_link_revision,
        expected_policy_revision: old.instruction.expected_policy_revision,
    };
    let whole = norito::encode_canonical(&InstructionBox::from(instruction.clone()))
        .map_err(|_| 1625u32)?;
    let controller = match old.controller {
        Some(frame) => {
            let (_, subject) = party(&frame.subject, addresses)?;
            if subject != frame.address.subject_id() {
                return Err(1625);
            }
            Some(AssetFiTransferControllerV1 {
                address: frame.address,
                subject,
                entrypoint: frame.entrypoint,
            })
        }
        None => None,
    };
    let receipt = AssetFiTransferReceiptV1 {
        asset_incarnation: old.asset_incarnation,
        network: old.network,
        execution_call_hash: old.execution_call_hash,
        instruction_hash: Hash::new(whole),
        instruction,
        authority: party(&old.authority, addresses)?.1,
        controller,
        fi: old.fi.moved(addresses)?.1,
        attestation: old.attestation.moved(addresses)?.1,
        link: old.link.moved(addresses)?.1,
        uid: old.uid,
        uid_policy_revision: old.uid_policy_revision,
        uid_policy_hash: old.uid_policy_hash,
        execution_height: old.execution_height,
        execution_time_ms: old.execution_time_ms,
        transcript_index: old.transcript_index,
    };
    Ok((
        format!("{RECEIPT}{def}/{wallet}/{occurrence}"),
        native(&receipt)?,
    ))
}

#[cfg(test)]
#[path = "links/tests.rs"]
pub(super) mod tests;
