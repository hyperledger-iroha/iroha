//! The BLS keys under which other chains know a committee that votes with ML-DSA-65.
//!
//! One seat is a private folder of its validator and one row of signed genesis
//! (`specs/sccp.md` §3.8 and §4.2.2 G0). Both are made from one key here. A validator whose folder
//! does not fit its row starts all the same and then certifies nothing for other chains, so each
//! author of a genesis compares them before it signs.

use std::path::{Path, PathBuf};

use color_eyre::eyre::{Result, WrapErr as _, ensure, eyre};
use iroha_core::sumeragi::finality::outbound::{enroll, enrolled_key};
use iroha_crypto::{Algorithm, KeyPair, PublicKey};
use iroha_data_model::{
    isi::SetParameter,
    parameter::{
        Parameter,
        sccp_outbound_seats::{SccpOutboundSeatV1, custom_parameter, parameter_id, seats},
    },
    prelude::InstructionBox,
};
use iroha_genesis::RawGenesisTransaction;
use iroha_model_base::peer::PeerId;

const SEED_DOMAIN: &[u8] = b"iroha:kagami:sccp-outbound:bls-normal:v1|";

/// A validator and the private folder of its outbound key, its `sumeragi.sccp_outbound_dir`.
#[derive(Clone, Debug)]
pub struct OutboundSeat {
    /// ML-DSA-65 consensus key of the validator.
    pub validator: PublicKey,
    /// Folder that holds the private half and the signing record.
    pub folder: PathBuf,
}

/// Make one key and one private folder for each seat, and return the rows for signed genesis.
///
/// [`public_file`] repeats the `validator` and the `key` of each row beside the folder, for a
/// reader that must not touch the private half.
///
/// # Errors
/// Refuses a folder that holds any file of a seat already, a validator without an ML-DSA-65 key
/// and storage failures. It never replaces a key.
pub fn enroll_seats(
    validators: &[OutboundSeat],
    seed: Option<&[u8]>,
) -> Result<Vec<SccpOutboundSeatV1>> {
    validators
        .iter()
        .zip(0_u16..)
        .map(|(seat, index)| {
            let key = match seed {
                Some(seed) => KeyPair::try_from_seed(
                    [SEED_DOMAIN, seed, &index.to_be_bytes()].concat(),
                    Algorithm::BlsNormal,
                )?,
                None => KeyPair::try_random_with_algorithm(Algorithm::BlsNormal)?,
            };
            let parent = seat
                .folder
                .parent()
                .ok_or_else(|| eyre!("the SCCP folder has no parent"))?;
            crate::custody::ensure_directory(parent)?;
            enroll(&seat.folder, &seat.validator, &key).wrap_err_with(|| {
                format!("make the SCCP folder `{}` of a seat", seat.folder.display())
            })?;
            let row = SccpOutboundSeatV1::new(PeerId::new(seat.validator.clone()), &key)?;
            let mut public = norito::json::to_value(&row)?;
            public
                .as_object_mut()
                .ok_or_else(|| eyre!("an SCCP seat is no JSON object"))?
                .retain(|field, _| matches!(field.as_str(), "validator" | "key"));
            crate::custody::write(
                public_file(&seat.folder),
                norito::json::to_json_pretty(&public)?,
            )?;
            Ok(row)
        })
        .collect()
}

/// `<folder>.public.json`, which names the key in the spelling of the genesis row.
fn public_file(folder: &Path) -> PathBuf {
    folder.with_extension("public.json")
}

/// Put the rows into the parameters of `manifest`, which execute before every other instruction.
///
/// # Errors
/// Refuses seats that no genesis may hold, and a manifest that has seats already.
pub fn append_seats(
    manifest: RawGenesisTransaction,
    rows: Vec<SccpOutboundSeatV1>,
) -> Result<RawGenesisTransaction> {
    let parameter = custom_parameter(rows)?;
    ensure!(
        !manifest
            .effective_parameters()?
            .custom()
            .contains_key(parameter_id()),
        "the genesis has SCCP seats already"
    );
    manifest
        .into_builder()
        .append_parameter(Parameter::Custom(parameter))
        .build_raw()
}

/// Refuse to sign `manifest` unless every validator holds the key of its own row.
///
/// `validators` are all validators of the network. A committee that votes with BLS needs no rows,
/// so that this check then passes. It changes no folder.
///
/// # Errors
/// Refuses missing or other rows, a folder that is missing, damaged, used by another network or
/// of another seat, and rows that SCCP would read too late.
pub fn require_seats(manifest: &RawGenesisTransaction, validators: &[OutboundSeat]) -> Result<()> {
    require_signed_seats(manifest.clone().parse()?.iter().flatten(), validators)
}

fn require_signed_seats<'a>(
    instructions: impl Iterator<Item = &'a InstructionBox>,
    validators: &[OutboundSeat],
) -> Result<()> {
    let mut rows = None;
    let mut initialized = false;
    for instruction in instructions {
        initialized |= super::sccp::initializes(instruction);
        if let Some(set) = instruction.as_any().downcast_ref::<SetParameter>()
            && let Parameter::Custom(custom) = set.inner()
            && custom.id() == parameter_id()
        {
            ensure!(
                !initialized,
                "the SCCP seats must stand before the SCCP initialization"
            );
            ensure!(
                rows.replace(seats(custom)?).is_none(),
                "the genesis sets its SCCP seats twice"
            );
        }
    }
    let Some(rows) = rows else {
        ensure!(
            validators
                .iter()
                .all(|seat| seat.validator.try_algorithm() != Ok(Algorithm::MlDsa)),
            "the genesis binds no BLS keys to its ML-DSA-65 validators, so SCCP could not start"
        );
        return Ok(());
    };
    ensure!(
        rows.len() == validators.len(),
        "the genesis has {} SCCP seats for {} validators",
        rows.len(),
        validators.len()
    );
    for (index, seat) in validators.iter().enumerate() {
        let row = rows
            .iter()
            .find(|row| *row.validator.public_key() == seat.validator)
            .ok_or_else(|| eyre!("validator {index} has no SCCP seat in the genesis"))?;
        let folder = seat.folder.display();
        let key = enrolled_key(&seat.folder, &seat.validator)
            .wrap_err_with(|| format!("SCCP folder `{folder}` of validator {index}"))?;
        ensure!(
            key == row.key,
            "SCCP folder `{folder}` holds another key than the seat of validator {index}"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests;
