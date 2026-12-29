//! Convert the executable of a stored trigger.
//!
//! The old release stores an instruction as the Base64 text of one frame. The frame holds the
//! wire name of the instruction and the frame of its content. An account in the content is its
//! complete old controller, so this release cannot read such an instruction.
//!
//! This module knows seven instructions completely: transfer, mint, burn, set and remove a
//! metadata value, execute a trigger, and log. Every other instruction is refused, also if this
//! release could read it. It may hold an account at a place that nobody has examined, and an
//! instruction that this release does not know would even stay in the State as unread bytes.
use super::{
    Checked,
    filters::{RetiredAsset, account, exact},
};
use iroha_data_model::{
    Domain,
    account::AccountController,
    asset::{AssetDefinition, AssetDefinitionId},
    isi::prelude::{
        Burn, BurnBox, ExecuteTrigger, InstructionBox, Log, Mint, MintBox, RemoveKeyValue,
        RemoveKeyValueBox, SetKeyValue, SetKeyValueBox, Transfer, TransferBox,
    },
    nft::{Nft, NftId},
    smart_contract::entrypoint::{EntrypointArgumentRecordV1, EntrypointValueAtomV1},
    transaction::executable::ContractInvocation,
    trigger::Trigger,
};
use iroha_model_base::{domain::DomainId, name::Name};
use iroha_primitives::{json::Json, numeric::Quantity};
use ivm_abi::pointer_abi::{PointerType, validate_tlv_bytes};
use norito::{
    NoritoDeserialize, NoritoSerialize,
    codec::{Decode, Encode},
    json,
};
use std::collections::BTreeMap;

type Map = BTreeMap<String, String>;

/// How every address of the old network starts. This release no longer reads such an address, so
/// a text that a program may read must not hold one. A word such as "testuser" is refused too.
const ADDRESS: &str = "testu";

#[derive(Encode, Decode)]
struct RetiredDomainTransfer {
    source: AccountController,
    object: DomainId,
    destination: AccountController,
}

#[derive(Encode, Decode)]
struct RetiredDefinitionTransfer {
    source: AccountController,
    object: AssetDefinitionId,
    destination: AccountController,
}

#[derive(Encode, Decode)]
struct RetiredAssetTransfer {
    source: RetiredAsset,
    object: Quantity,
    destination: AccountController,
}

#[derive(Encode, Decode)]
struct RetiredNftTransfer {
    source: AccountController,
    object: NftId,
    destination: AccountController,
}

#[derive(Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::isi::transfer::TransferBox")]
enum RetiredTransfer {
    Domain(RetiredDomainTransfer),
    AssetDefinition(RetiredDefinitionTransfer),
    Asset(RetiredAssetTransfer),
    Nft(RetiredNftTransfer),
}

#[derive(Encode, Decode)]
struct RetiredSupply {
    object: Quantity,
    destination: RetiredAsset,
}

#[derive(Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::isi::mint_burn::MintBox")]
// The second variant only counts the runs of a trigger.
#[allow(variant_size_differences)]
enum RetiredMint {
    Asset(RetiredSupply),
    TriggerRepetitions(Mint<u32, Trigger>),
}

#[derive(Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::isi::mint_burn::BurnBox")]
// The second variant only counts the runs of a trigger.
#[allow(variant_size_differences)]
enum RetiredBurn {
    Asset(RetiredSupply),
    TriggerRepetitions(Burn<u32, Trigger>),
}

#[derive(Encode, Decode)]
struct RetiredAccountValue {
    object: AccountController,
    key: Name,
    value: Json,
}

#[derive(Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::isi::SetKeyValueBox")]
enum RetiredSetValue {
    Domain(SetKeyValue<Domain>),
    Account(RetiredAccountValue),
    AssetDefinition(SetKeyValue<AssetDefinition>),
    Nft(SetKeyValue<Nft>),
    Trigger(SetKeyValue<Trigger>),
}

#[derive(Encode, Decode)]
struct RetiredAccountKey {
    object: AccountController,
    key: Name,
}

#[derive(Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::isi::RemoveKeyValueBox")]
enum RetiredRemoveValue {
    Domain(RemoveKeyValue<Domain>),
    Account(RetiredAccountKey),
    AssetDefinition(RemoveKeyValue<AssetDefinition>),
    Nft(RemoveKeyValue<Nft>),
    Trigger(RemoveKeyValue<Trigger>),
}

/// Read the frame of one instruction.
fn content<T>(frame: &[u8]) -> Checked<T>
where
    T: for<'a> NoritoDeserialize<'a> + NoritoSerialize,
{
    norito::decode_canonical(frame).map_err(|_| 882)
}

fn transfer(old: RetiredTransfer, addresses: &Map) -> Checked<TransferBox> {
    let named = |old: &AccountController| account(old, addresses);
    Ok(match old {
        RetiredTransfer::Domain(old) => TransferBox::Domain(Transfer::domain(
            named(&old.source)?,
            old.object,
            named(&old.destination)?,
        )),
        RetiredTransfer::AssetDefinition(old) => TransferBox::AssetDefinition(
            Transfer::asset_definition(named(&old.source)?, old.object, named(&old.destination)?),
        ),
        RetiredTransfer::Asset(old) => TransferBox::Asset(Transfer::asset_quantity(
            old.source.project(addresses)?,
            old.object,
            named(&old.destination)?,
        )),
        RetiredTransfer::Nft(old) => TransferBox::Nft(Transfer::nft(
            named(&old.source)?,
            old.object,
            named(&old.destination)?,
        )),
    })
}

/// Convert one stored instruction. `None` means that its text stays as it is.
///
/// # Errors
///
/// 880: another form than one name and one frame. 881: an instruction that this module does not
/// know. 882: a content that is not that instruction. 883: the new instruction cannot be written.
/// 886: a text that holds an address of the old network and that a program may read.
pub(super) fn instruction(raw: &str, addresses: &Map) -> Checked<Option<String>> {
    let (name, frame) = exact::<(String, Vec<u8>)>(raw, 880)?;
    let new: InstructionBox = match name.as_str() {
        TransferBox::WIRE_ID => transfer(content::<RetiredTransfer>(&frame)?, addresses)?.into(),
        MintBox::WIRE_ID => match content::<RetiredMint>(&frame)? {
            RetiredMint::Asset(old) => {
                let asset = old.destination.project(addresses)?;
                MintBox::Asset(Mint::asset_quantity(old.object, asset)).into()
            }
            RetiredMint::TriggerRepetitions(mint) => MintBox::TriggerRepetitions(mint).into(),
        },
        BurnBox::WIRE_ID => match content::<RetiredBurn>(&frame)? {
            RetiredBurn::Asset(old) => {
                let asset = old.destination.project(addresses)?;
                BurnBox::Asset(Burn::asset_quantity(old.object, asset)).into()
            }
            RetiredBurn::TriggerRepetitions(burn) => BurnBox::TriggerRepetitions(burn).into(),
        },
        // The value is data, as every other metadata value of the State. It stays as it is.
        SetKeyValueBox::WIRE_ID => match content::<RetiredSetValue>(&frame)? {
            RetiredSetValue::Domain(set) => SetKeyValueBox::Domain(set),
            RetiredSetValue::Account(old) => SetKeyValueBox::Account(SetKeyValue::account(
                account(&old.object, addresses)?,
                old.key,
                old.value,
            )),
            RetiredSetValue::AssetDefinition(set) => SetKeyValueBox::AssetDefinition(set),
            RetiredSetValue::Nft(set) => SetKeyValueBox::Nft(set),
            RetiredSetValue::Trigger(set) => SetKeyValueBox::Trigger(set),
        }
        .into(),
        RemoveKeyValueBox::WIRE_ID => match content::<RetiredRemoveValue>(&frame)? {
            RetiredRemoveValue::Domain(remove) => RemoveKeyValueBox::Domain(remove),
            RetiredRemoveValue::Account(old) => RemoveKeyValueBox::Account(
                RemoveKeyValue::account(account(&old.object, addresses)?, old.key),
            ),
            RetiredRemoveValue::AssetDefinition(remove) => {
                RemoveKeyValueBox::AssetDefinition(remove)
            }
            RetiredRemoveValue::Nft(remove) => RemoveKeyValueBox::Nft(remove),
            RetiredRemoveValue::Trigger(remove) => RemoveKeyValueBox::Trigger(remove),
        }
        .into(),
        ExecuteTrigger::WIRE_ID => {
            // The called trigger can hand its arguments to a contract.
            let call = content::<ExecuteTrigger>(&frame)?;
            without_address(call.args.get().as_bytes())?;
            call.into()
        }
        Log::WIRE_ID => content::<Log>(&frame)?.into(),
        _ => return Err(881),
    };
    let text = json::to_json(&new).map_err(|_| 883u32)?;
    Ok((text != raw).then_some(text))
}

fn without_address(text: &[u8]) -> Checked<()> {
    if text
        .windows(ADDRESS.len())
        .any(|part| part == ADDRESS.as_bytes())
    {
        return Err(886);
    }
    Ok(())
}

/// Require that a contract call names no account in its arguments.
///
/// The old release refuses fixed arguments for a trigger that is one contract call, but not for
/// a call inside a batch. Nobody has reviewed how to convert them, so they are refused.
///
/// # Errors
///
/// 885: an account, a value that can hold one, or a record in another form. 886: a text that
/// holds an address of the old network.
pub(super) fn call(invocation: &ContractInvocation) -> Checked<()> {
    let Some(arguments) = &invocation.arguments else {
        return Ok(());
    };
    let record: EntrypointArgumentRecordV1 =
        norito::decode_canonical(arguments.as_bytes()).map_err(|_| 885u32)?;
    for atom in &record.atoms {
        let EntrypointValueAtomV1::Pointer(pointer) = atom else {
            continue;
        };
        let value = validate_tlv_bytes(pointer).map_err(|_| 885u32)?;
        // The same types as in the contract rows (`state_rows`), and the account itself.
        if matches!(
            value.type_id,
            PointerType::AccountId
                | PointerType::AssetId
                | PointerType::NoritoBytes
                | PointerType::AxtDescriptor
                | PointerType::ProofBlob
                | PointerType::SoracloudRequest
                | PointerType::SoracloudResponse
                | PointerType::AxtAnchoredSpendV1
        ) {
            return Err(885);
        }
        without_address(value.payload)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "instructions/tests.rs"]
mod tests;
