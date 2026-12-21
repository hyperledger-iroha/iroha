//! Canonical, network-independent intent for the two keyed State changes at founding.
//! Only the authenticated genesis input owner can schedule them. A parameter read from
//! World, a snapshot or a later transaction carries no authority.

use std::collections::BTreeMap;

use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    NetworkId,
    parameter::CustomParameter,
    runtime::{
        definition::{DefinitionDescriptorV1, DefinitionId, DefinitionLookup},
        lifecycle::ChangeSetV1,
    },
};
use iroha_primitives::json::Json;

use super::{next_change_set, schema_digest};
use crate::execution_attempt::{ExecutionAttemptError, canonical_decode_attempt_error};

pub(crate) const PARAMETER: &str = "runtime_upgrade_to_keyed_v1";
pub(crate) const MAX_BYTES: usize = 1_024;

/// Restrict the immutable catalog to founded rows plus the first publication.
/// No future definitions leak into the predecessor or need cloning for projection.
struct ProjectedDefinitions<'a> {
    catalog: &'a crate::runtime::ReleaseCatalog,
    added: BTreeMap<DefinitionId, DefinitionDescriptorV1>,
}

impl DefinitionLookup for ProjectedDefinitions<'_> {
    fn definition(&self, id: &DefinitionId) -> Option<&DefinitionDescriptorV1> {
        if self.catalog.baseline_definitions.binary_search(id).is_ok() {
            self.catalog.definitions.get(id)
        } else {
            self.added.get(id)
        }
    }
}

#[derive(Debug, PartialEq, Eq, norito::derive::JsonSerialize, norito::derive::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Recipe {
    baseline: String,
    kernel_height: u64,
    kernel_qualification: String,
    kernel_selection: String,
    cutover_height: u64,
    cutover_qualification: String,
    keyed_selection: String,
    schema: String,
}

/// Create the signed-genesis recipe for a new Global ML-DSA committee and
/// return the expected keyed State schema digest. Use four fixed seats or
/// an NPoS root with the signed PQ beacon. Insert the parameter after the
/// original runtime notice policy. Neither step is activated by genesis.
/// Each needs ordinary notice and support from the entire effective committee.
///
/// # Errors
/// Rejects unordered heights, missing or repeated qualification digests, and any
/// release that cannot derive both exact successors from its baseline.
pub fn genesis_recipe(
    heights: [u64; 2],
    qualifications: [[u8; 32]; 2],
) -> Result<(CustomParameter, [u8; 32]), String> {
    // The eventual network id hashes this very recipe. Derive only network-independent
    // fields here and discard both drafts. Execution reconstructs them on the real root.
    let draft = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
        b"iroha:keyed-state:genesis-draft:v1",
    )));
    let (recipe, _, schema) = derive(draft, heights, qualifications)?;
    let payload = Json::try_new(&recipe).map_err(|error| error.to_string())?;
    let id = PARAMETER
        .parse()
        .map_err(|_| "invalid keyed State recipe id")?;
    Ok((CustomParameter::new(id, payload), schema))
}

fn derive(
    network: NetworkId,
    heights: [u64; 2],
    qualifications: [[u8; 32]; 2],
) -> Result<(Recipe, [ChangeSetV1; 2], [u8; 32]), String> {
    // The earliest support transaction can commit at height two. Activation runs
    // at block start, before that block's Network transactions.
    if heights[0] < 3 || heights[1] <= heights[0] || heights[1] == u64::MAX {
        return Err("keyed State needs two increasing heights after the support window".into());
    }
    if qualifications[0] == qualifications[1] || qualifications.contains(&[0; 32]) {
        return Err("keyed State requires two distinct nonzero qualifications".into());
    }
    let catalog = crate::runtime::release_catalog().map_err(|error| error.to_string())?;
    let mut definitions = ProjectedDefinitions {
        catalog,
        added: BTreeMap::new(),
    };
    let first = next_change_set(
        network,
        &catalog.baseline,
        &definitions,
        heights[0],
        qualifications[0],
    )?;
    let adopted = first
        .apply(&catalog.baseline, &definitions)
        .map_err(|error| error.to_string())?;
    definitions.added = adopted.published;
    let second = next_change_set(
        network,
        &adopted.selection,
        &definitions,
        heights[1],
        qualifications[1],
    )?;
    let keyed = second
        .apply(&adopted.selection, &definitions)
        .map_err(|error| error.to_string())?;
    let schema = schema_digest(&keyed.selection)?;
    let recipe = Recipe {
        baseline: hex::encode(first.predecessor.0),
        kernel_height: first.effective_height,
        kernel_qualification: hex::encode(first.qualification),
        kernel_selection: hex::encode(first.successor.0),
        cutover_height: second.effective_height,
        cutover_qualification: hex::encode(second.qualification),
        keyed_selection: hex::encode(second.successor.0),
        schema: hex::encode(schema),
    };
    Ok((recipe, [first, second], schema))
}

/// Reconstruct both transitions from the original signed intent. No caller supplies
/// a definition, transition, selection, target network override or support signature.
pub(crate) fn reconstruct(
    network: NetworkId,
    original: &CustomParameter,
) -> Result<[ChangeSetV1; 2], ExecutionAttemptError<String>> {
    let payload = original.payload();
    if original.id().name().as_ref() != PARAMETER || payload.get().len() > MAX_BYTES {
        return Err("invalid keyed State recipe identity or size".into());
    }
    let decoding = |error| canonical_decode_attempt_error(error, |error| error.to_string());
    let recipe: Recipe = norito::core::classify_decode_attempt(|| {
        norito::json::from_str(payload.get()).map_err(norito::json::Error::into_core_error)
    })
    .map_err(decoding)?;
    let mut qualifications = [[0; 32]; 2];
    for (text, digest) in [&recipe.kernel_qualification, &recipe.cutover_qualification]
        .into_iter()
        .zip(&mut qualifications)
    {
        hex::decode_to_slice(text, digest).map_err(|_| "invalid keyed State qualification")?;
    }
    let (expected, changes, _) = derive(
        network,
        [recipe.kernel_height, recipe.cutover_height],
        qualifications,
    )?;
    let canonical =
        norito::core::classify_decode_attempt(|| Json::try_new(&expected)).map_err(decoding)?;
    if recipe != expected || payload != &canonical {
        return Err("keyed State recipe does not match the exact canonical successors".into());
    }
    Ok(changes)
}

#[cfg(test)]
mod tests;
