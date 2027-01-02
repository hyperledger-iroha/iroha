//! Canonical, network-independent intent for the keyed State changes at founding: the two
//! keyed State steps, optionally followed by the three that select the Stock race profile.
//! The Taira foundation also schedules retirement of the drained session migration.
//! Only the authenticated genesis input owner can schedule them. A parameter read from
//! World, a snapshot or a later transaction carries no authority.

use std::collections::{BTreeMap, BTreeSet};

use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    NetworkId,
    parameter::CustomParameter,
    runtime::{
        definition::{DefinitionDescriptorV1, DefinitionId, DefinitionLookup, RootSelectionV1},
        lifecycle::ChangeSetV1,
    },
};
use iroha_primitives::json::Json;

use super::{next_change_set, schema_digest};
use crate::{
    execution_attempt::{ExecutionAttemptError, canonical_decode_attempt_error},
    runtime::{
        catalog::{self, GlobalFoundation, MigrationStep, additions::RUNTIME_LIFECYCLE},
        stock_replay,
    },
};

pub(crate) const PARAMETER: &str = "runtime_upgrade_to_keyed_v1";
pub(crate) const MAX_BYTES: usize = 2_048;

/// Select only from original signed instructions, never from the recipe's baseline field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FoundingRoot {
    Baseline,
    TairaCars,
}

/// The sole non-baseline root eligible for a founding Stock plan. Its signed marker
/// authenticates both the initial selection and the exact publication history.
pub(crate) fn taira_foundation() -> Result<&'static GlobalFoundation, String> {
    crate::runtime::release_catalog()
        .map_err(|error| error.to_string())?
        .global_foundations()
        .iter()
        .find(|found| found.taira_cars())
        .ok_or_else(|| "release lacks the Taira Cars foundation".into())
}

/// Restrict the immutable catalog to founded rows plus prior steps' publications.
/// No future definitions leak into the predecessor or need cloning for projection.
struct ProjectedDefinitions<'a> {
    catalog: &'a crate::runtime::ReleaseCatalog,
    foundation: Option<&'a GlobalFoundation>,
    added: BTreeMap<DefinitionId, DefinitionDescriptorV1>,
}

impl DefinitionLookup for ProjectedDefinitions<'_> {
    fn definition(&self, id: &DefinitionId) -> Option<&DefinitionDescriptorV1> {
        let original = match self.foundation {
            Some(foundation) => foundation.definitions.get(id),
            None if self.catalog.baseline_definitions.binary_search(id).is_ok() => {
                self.catalog.definitions.get(id)
            }
            None => None,
        };
        original.or_else(|| self.added.get(id))
    }
}

impl ProjectedDefinitions<'_> {
    /// Project a step over the exact published rows. The Taira plan must retain
    /// its original ML-DSA ballot policy across the Stock storage rebindings.
    fn project(
        &mut self,
        predecessor: &RootSelectionV1,
        change: &ChangeSetV1,
    ) -> Result<RootSelectionV1, String> {
        let applied = change
            .apply(predecessor, self)
            .map_err(|error| error.to_string())?;
        let next = applied.selection;
        if self.foundation.is_some() {
            if let Some(id) = self.catalog.unsupported(&next) {
                return Err(format!("unsupported Taira Stock successor definition {id}"));
            }
            if !catalog::single_rebind::preserves_poll_foundation(predecessor, &next)
                .map_err(|error| error.to_string())?
                || !catalog::single_rebind::mldsa_poll_owner(&next)
                    .map_err(|error| error.to_string())?
                || !crate::runtime::application_polls_enabled(&next)
                    .map_err(|error| error.to_string())?
            {
                return Err("Taira Stock successor changes the signed poll policy".into());
            }
        }
        self.added.extend(applied.published);
        Ok(next)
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
    /// Absent unless the founders also select the Stock race profile.
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    stock: Option<StockRecipe>,
}

/// The three steps that take a keyed root to the Stock race profile, in order.
#[derive(Debug, PartialEq, Eq, norito::derive::JsonSerialize, norito::derive::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct StockRecipe {
    lifecycle_height: u64,
    lifecycle_qualification: String,
    lifecycle_selection: String,
    start_height: u64,
    start_qualification: String,
    start_selection: String,
    cutover_height: u64,
    cutover_qualification: String,
    cutover_selection: String,
    /// Mandatory only on the signed Taira foundation. A baseline plan has no such grant.
    #[norito(default)]
    #[norito(skip_serializing_if = "Option::is_none")]
    retire: Option<RetirementRecipe>,
}

#[derive(Debug, PartialEq, Eq, norito::derive::JsonSerialize, norito::derive::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct RetirementRecipe {
    height: u64,
    qualification: String,
    selection: String,
}

/// Heights and qualification digests of the Stock steps of a founding plan: the runtime
/// lifecycle tables, the start of the session migration and its cutover. A new root has no
/// session to copy, so the cutover may follow the start at the next height.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StockFounding {
    /// Strictly increasing heights, all after the keyed State cutover.
    pub heights: [u64; 3],
    /// Distinct nonzero digests, none shared with the keyed State steps.
    pub qualifications: [[u8; 32]; 3],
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
    genesis_recipe_with(heights, qualifications, None)
}

/// [`genesis_recipe`], with the optional Stock steps. The returned digest is the schema of the
/// last selection of the plan, the one a paid session is witnessed under.
///
/// # Errors
/// As [`genesis_recipe`], and when a Stock step is unordered, unqualified or does not apply.
pub fn genesis_recipe_with(
    heights: [u64; 2],
    qualifications: [[u8; 32]; 2],
    stock: Option<StockFounding>,
) -> Result<(CustomParameter, [u8; 32]), String> {
    recipe_for(FoundingRoot::Baseline, heights, qualifications, stock, None)
}

/// Derive all six Stock steps from the signed Taira Cars foundation and return
/// the final schema digest. Include that exact foundation and the runtime notice
/// before the returned parameter in a Global ML-DSA NPoS genesis with the PQ beacon.
/// Each step still needs ordinary notice and unanimous effective committee support.
/// Allow at least one intervening block to drain old session storage after cutover.
/// The normal migration guard independently requires a completed drain at activation.
///
/// # Errors
/// Rejects a missing foundation, invalid heights or qualifications, or a release
/// unable to derive every step from this foundation's published definitions.
pub fn taira_stock_genesis_recipe(
    heights: [u64; 2],
    qualifications: [[u8; 32]; 2],
    stock: StockFounding,
    retire_height: u64,
    retire_qualification: [u8; 32],
) -> Result<(CustomParameter, [u8; 32]), String> {
    recipe_for(
        FoundingRoot::TairaCars,
        heights,
        qualifications,
        Some(stock),
        Some((retire_height, retire_qualification)),
    )
}

fn recipe_for(
    root: FoundingRoot,
    heights: [u64; 2],
    qualifications: [[u8; 32]; 2],
    stock: Option<StockFounding>,
    retire: Option<(u64, [u8; 32])>,
) -> Result<(CustomParameter, [u8; 32]), String> {
    // The eventual network id hashes this very recipe. Derive only network-independent
    // fields here and discard the drafts. Execution reconstructs them on the real root.
    let draft = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
        b"iroha:keyed-state:genesis-draft:v1",
    )));
    let (recipe, _, schema) = derive(draft, root, heights, qualifications, stock, retire)?;
    let payload = Json::try_new(&recipe).map_err(|error| error.to_string())?;
    if payload.get().len() > MAX_BYTES {
        return Err("keyed State founding recipe exceeds the signed payload limit".into());
    }
    let id = PARAMETER
        .parse()
        .map_err(|_| "invalid keyed State recipe id")?;
    Ok((CustomParameter::new(id, payload), schema))
}

fn derive(
    network: NetworkId,
    root: FoundingRoot,
    heights: [u64; 2],
    qualifications: [[u8; 32]; 2],
    stock: Option<StockFounding>,
    retire: Option<(u64, [u8; 32])>,
) -> Result<(Recipe, Vec<ChangeSetV1>, [u8; 32]), String> {
    // The earliest support transaction can commit at height two. Activation runs
    // at block start, before that block's Network transactions.
    if heights[0] < 3 || heights[1] <= heights[0] || heights[1] == u64::MAX {
        return Err("keyed State needs two increasing heights after the support window".into());
    }
    if qualifications[0] == qualifications[1] || qualifications.contains(&[0; 32]) {
        return Err("keyed State requires two distinct nonzero qualifications".into());
    }
    let catalog = crate::runtime::release_catalog().map_err(|error| error.to_string())?;
    let foundation = match (root, retire) {
        (FoundingRoot::Baseline, None) => None,
        (FoundingRoot::Baseline, Some(_)) => {
            return Err("Stock retirement requires the Taira foundation".into());
        }
        (FoundingRoot::TairaCars, Some(_)) if stock.is_some() => Some(taira_foundation()?),
        (FoundingRoot::TairaCars, _) => return Err("Taira requires all six Stock steps".into()),
    };
    let predecessor = foundation.map_or(&catalog.baseline, |found| &found.selection);
    let mut definitions = ProjectedDefinitions {
        catalog,
        foundation,
        added: BTreeMap::new(),
    };
    let first = next_change_set(
        network,
        predecessor,
        &definitions,
        heights[0],
        qualifications[0],
    )?;
    let adopted = definitions.project(predecessor, &first)?;
    let second = next_change_set(
        network,
        &adopted,
        &definitions,
        heights[1],
        qualifications[1],
    )?;
    let mut selection = definitions.project(&adopted, &second)?;
    let mut changes = vec![first, second];
    let mut stock = stock
        .map(|plan| {
            derive_stock(
                network,
                heights[1],
                &qualifications,
                plan,
                &mut selection,
                &mut definitions,
                &mut changes,
            )
        })
        .transpose()?;
    if let Some((height, qualification)) = retire {
        let plan = stock.as_mut().ok_or("missing Stock cutover")?;
        // The cutover block records CutOver. Only a subsequent block can record
        // Drained, even with no old sessions. Retirement checks it at block start.
        if height.saturating_sub(plan.cutover_height) < 2 || height == u64::MAX {
            return Err("Stock retirement needs a drain block after cutover".into());
        }
        if qualification == [0; 32]
            || changes
                .iter()
                .any(|step| step.qualification == qualification)
        {
            return Err("Stock retirement requires a sixth distinct nonzero qualification".into());
        }
        let change = catalog
            .migration_step(
                stock_replay::MIGRATION,
                MigrationStep::Retire,
                &selection,
                &definitions,
                network,
                height,
                qualification,
            )
            .map_err(|error| error.to_string())?;
        selection = definitions.project(&selection, &change)?;
        plan.retire = Some(RetirementRecipe {
            height,
            qualification: hex::encode(qualification),
            selection: hex::encode(change.successor.0),
        });
        changes.push(change);
    }
    if root == FoundingRoot::TairaCars && !stock_replay::selected(&selection) {
        return Err("Taira founding steps did not select Stock replay".into());
    }
    let schema = schema_digest(&selection)?;
    let [first, second] = [&changes[0], &changes[1]];
    let recipe = Recipe {
        baseline: hex::encode(first.predecessor.0),
        kernel_height: first.effective_height,
        kernel_qualification: hex::encode(first.qualification),
        kernel_selection: hex::encode(first.successor.0),
        cutover_height: second.effective_height,
        cutover_qualification: hex::encode(second.qualification),
        keyed_selection: hex::encode(second.successor.0),
        schema: hex::encode(schema),
        stock,
    };
    Ok((recipe, changes, schema))
}

/// Append the three compiled Stock steps after the keyed State cutover. Each is the change set
/// the release drafts for a running root, so founding adds no transition of its own.
fn derive_stock(
    network: NetworkId,
    keyed_height: u64,
    keyed_qualifications: &[[u8; 32]; 2],
    plan: StockFounding,
    selection: &mut RootSelectionV1,
    definitions: &mut ProjectedDefinitions<'_>,
    changes: &mut Vec<ChangeSetV1>,
) -> Result<StockRecipe, String> {
    let [lifecycle, start, cutover] = plan.heights;
    if lifecycle <= keyed_height || start <= lifecycle || cutover <= start || cutover == u64::MAX {
        return Err("Stock needs three increasing heights after the keyed State cutover".into());
    }
    let mut seen: BTreeSet<_> = keyed_qualifications.iter().copied().collect();
    if plan
        .qualifications
        .iter()
        .any(|digest| *digest == [0; 32] || !seen.insert(*digest))
    {
        return Err("Stock requires three further distinct nonzero qualifications".into());
    }
    let catalog = definitions.catalog;
    let mut selections = Vec::with_capacity(plan.heights.len());
    for (step, (height, qualification)) in plan
        .heights
        .into_iter()
        .zip(plan.qualifications)
        .enumerate()
    {
        let change = match step {
            0 => catalog.activation(
                RUNTIME_LIFECYCLE.module,
                selection,
                definitions,
                network,
                height,
                qualification,
            ),
            _ => catalog.migration_step(
                stock_replay::MIGRATION,
                if step == 1 {
                    MigrationStep::Start
                } else {
                    MigrationStep::CutOver
                },
                selection,
                definitions,
                network,
                height,
                qualification,
            ),
        }
        .map_err(|error| error.to_string())?;
        *selection = definitions.project(selection, &change)?;
        selections.push(hex::encode(change.successor.0));
        changes.push(change);
    }
    let [lifecycle_selection, start_selection, cutover_selection] =
        <[String; 3]>::try_from(selections).map_err(|_| "incomplete Stock founding plan")?;
    let [
        lifecycle_qualification,
        start_qualification,
        cutover_qualification,
    ] = plan.qualifications.map(hex::encode);
    Ok(StockRecipe {
        lifecycle_height: lifecycle,
        lifecycle_qualification,
        lifecycle_selection,
        start_height: start,
        start_qualification,
        start_selection,
        cutover_height: cutover,
        cutover_qualification,
        cutover_selection,
        retire: None,
    })
}

/// Reconstruct every transition from the original signed intent. No caller supplies
/// a definition, transition, selection, target network override or support signature.
pub(crate) fn reconstruct(
    network: NetworkId,
    root: FoundingRoot,
    original: &CustomParameter,
) -> Result<Vec<ChangeSetV1>, ExecutionAttemptError<String>> {
    let payload = original.payload();
    if original.id().name().as_ref() != PARAMETER || payload.get().len() > MAX_BYTES {
        return Err("invalid keyed State recipe identity or size".into());
    }
    let decoding = |error| canonical_decode_attempt_error(error, |error| error.to_string());
    let recipe: Recipe = norito::core::classify_decode_attempt(|| {
        norito::json::from_str(payload.get()).map_err(norito::json::Error::into_core_error)
    })
    .map_err(decoding)?;
    let digest = |text: &String| {
        let mut digest = [0; 32];
        hex::decode_to_slice(text, &mut digest)
            .map(|()| digest)
            .map_err(|_| "invalid keyed State qualification")
    };
    let qualifications = [
        digest(&recipe.kernel_qualification)?,
        digest(&recipe.cutover_qualification)?,
    ];
    let stock = match &recipe.stock {
        Some(stock) => Some(StockFounding {
            heights: [
                stock.lifecycle_height,
                stock.start_height,
                stock.cutover_height,
            ],
            qualifications: [
                digest(&stock.lifecycle_qualification)?,
                digest(&stock.start_qualification)?,
                digest(&stock.cutover_qualification)?,
            ],
        }),
        None => None,
    };
    let retire = match recipe.stock.as_ref().and_then(|plan| plan.retire.as_ref()) {
        Some(step) => Some((step.height, digest(&step.qualification)?)),
        None => None,
    };
    let (expected, changes, _) = derive(
        network,
        root,
        [recipe.kernel_height, recipe.cutover_height],
        qualifications,
        stock,
        retire,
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
