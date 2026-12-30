//! Found a disposable Global root whose own signed genesis schedules keyed State.
//!
//! `specs/runtime_upgrades.md` ("Founding a Global root with scheduled keyed State") defines
//! this route. The founding ML-DSA key authorizes two future change sets of a **new** root.
//! Height one keeps the World baseline and records both schedules without support. Each step
//! then needs its committed notice and the signature of every validator's own node, exactly as
//! a change Parliament scheduled would. The stock daemon runs all of it.
//!
//! This is not a Parliament decision and cannot stand in for one. It changes no existing
//! network, and nothing here writes a schedule, a selection or a support signature.

use super::harness::{self, NOTICE, RuntimeView, ScheduledChangeSet};
use eyre::{Result, WrapErr, ensure, eyre};
use iroha_core::runtime::{
    keyed_state::{genesis_recipe, schema_digest},
    release_catalog,
};
use iroha_crypto::{Algorithm, Hash, KeyPair};
use iroha_data_model::{
    NetworkId,
    isi::SetParameter,
    parameter::{CustomParameter, Parameter},
    runtime::{
        definition::{RootSelectionV1, SelectionId},
        keyed_state::profile_id,
        lifecycle::{ChangeSetStatusV1, RootScopeV1, SelectionTransitionV1},
    },
};
use iroha_test_network::{Network, NetworkBuilder};
use norito::json;
use std::{fs, path::Path};

/// Effective heights of the kernel adoption and the profile cutover. Each leaves room for four
/// support transactions, one per block, after the previous step and the one-block notice.
const HEIGHTS: [u64; 2] = [8, 16];
/// Evidence names of the two steps, in order.
const STEPS: [&str; 2] = ["kernel-adoption", "profile-cutover"];

/// What the founding key signs, derived from the release and the qualification artifact.
pub(super) struct Plan {
    recipe: CustomParameter,
    qualifications: [[u8; 32]; 2],
    schema: [u8; 32],
}

/// Both activated steps, as every validator reports them.
pub(super) struct Founded {
    /// Identity of each activated change set, in order.
    pub(super) change_sets: [String; 2],
    /// The keyed selection every validator commits.
    pub(super) selection: SelectionId,
    /// Digest of the keyed schema that selection installs.
    pub(super) schema: String,
    /// The height at which the root selected keyed State.
    pub(super) cutover: u64,
}

/// The recipe requires a different digest for each step, so each binds the whole artifact
/// under its own domain.
fn qualification(step: &str, evidence: &[u8]) -> [u8; 32] {
    let mut preimage = format!("iroha:keyed-founding-rehearsal:{step}:v1\0").into_bytes();
    preimage.extend_from_slice(evidence);
    Hash::new(preimage).into()
}

impl Plan {
    /// Derive the recipe this release would sign for `evidence`.
    pub(super) fn new(evidence: &[u8]) -> Result<Self> {
        let qualifications = STEPS.map(|step| qualification(step, evidence));
        let (recipe, schema) =
            genesis_recipe(HEIGHTS, qualifications).map_err(|error| eyre!(error))?;
        Ok(Self {
            recipe,
            qualifications,
            schema,
        })
    }

    /// Sign the recipe into genesis, after the notice policy `builder` already carries, with a
    /// fresh founding key and four fixed ML-DSA validators independent of it.
    pub(super) fn configure(&self, builder: NetworkBuilder) -> Result<NetworkBuilder> {
        let founder = KeyPair::try_random_with_algorithm(Algorithm::MlDsa)
            .wrap_err("generate the disposable founding key")?;
        Ok(builder
            .with_permissioned_consensus()
            .with_ml_dsa_validators()
            .with_genesis_keypair(founder)
            .with_genesis_instruction(SetParameter::new(Parameter::Custom(self.recipe.clone()))))
    }

    /// Accept only the two schedules genesis recorded, before any validator supported them.
    fn schedules(&self, network: NetworkId, view: &RuntimeView) -> Result<[ScheduledChangeSet; 2]> {
        let baseline = release_catalog()?.baseline_id;
        ensure!(
            view.selection_id_hex == baseline.to_string(),
            "genesis must keep the baseline selection"
        );
        let mut records: Vec<_> = view.records.iter().collect();
        records.sort_by_key(|(_, record)| record.change_set.effective_height);
        let [(kernel_id, kernel), (cutover_id, cutover)] = records.as_slice() else {
            return Err(eyre!("genesis must record exactly two schedules"));
        };
        for (step, (listed, record)) in [(kernel_id, kernel), (cutover_id, cutover)]
            .into_iter()
            .enumerate()
        {
            let change = &record.change_set;
            ensure!(
                *listed == hex::encode(change.id()?.0)
                    && record.status == ChangeSetStatusV1::Scheduled
                    && record.approved_height == 1
                    && record.notice == NOTICE
                    && record.attestations.is_empty(),
                "{} is not an unsupported schedule of the signed genesis",
                STEPS[step]
            );
            ensure!(
                change.network == network
                    && change.root == RootScopeV1::Universal
                    && change.effective_height == HEIGHTS[step]
                    && change.qualification == self.qualifications[step],
                "{} differs from the signed recipe",
                STEPS[step]
            );
        }
        ensure!(
            kernel.change_set.predecessor == baseline
                && matches!(
                    kernel.change_set.transitions.as_slice(),
                    [SelectionTransitionV1::SetKernel(_)]
                )
                && cutover.change_set.predecessor == kernel.change_set.successor
                && cutover
                    .change_set
                    .transitions
                    .contains(&SelectionTransitionV1::SetCommitmentProfile(profile_id())),
            "genesis must schedule the kernel adoption, then the keyed cutover from it"
        );
        let scheduled = |record: &iroha_data_model::runtime::lifecycle::ChangeSetRecordV1| {
            Ok::<_, eyre::Report>(ScheduledChangeSet {
                id: record.change_set.id()?,
                change_set: record.change_set.clone(),
            })
        };
        Ok([scheduled(kernel)?, scheduled(cutover)?])
    }

    /// Have every validator support each recorded schedule, then carry the chain through both
    /// effective heights. Retain each validator's own runtime view before and after.
    ///
    /// # Errors
    /// The validators disagree about what genesis scheduled, one refuses its support, or a
    /// step does not activate at its signed height on every validator.
    pub(super) fn activate(&self, network: &Network, output: &Path) -> Result<Founded> {
        let mut agreed: Option<[ScheduledChangeSet; 2]> = None;
        for (seat, peer) in network.validators().iter().enumerate() {
            let route = peer.client().client().get_runtime_upgrades_json()?;
            fs::write(
                output.join(format!("genesis-schedules-seat-{seat}.json")),
                json::to_json_pretty(&route)?,
            )?;
            let found = self
                .schedules(network.network_id(), &RuntimeView::from_route(&route)?)
                .wrap_err_with(|| format!("seat {seat}"))?;
            if let Some(first) = &agreed {
                ensure!(
                    first
                        .iter()
                        .zip(&found)
                        .all(|(a, b)| a.id == b.id && a.change_set == b.change_set),
                    "seat {seat} records other genesis schedules"
                );
            } else {
                agreed = Some(found);
            }
        }
        let schedules = agreed.ok_or_else(|| eyre!("the network has no validators"))?;
        let change_sets = schedules.each_ref().map(|step| hex::encode(step.id.0));
        let selection = schedules[1].change_set.successor;
        let client = network.client();
        for (step, scheduled) in STEPS.into_iter().zip(schedules) {
            harness::attest_on_every_validator(network, &client, &scheduled)
                .wrap_err_with(|| format!("{step} support"))?;
            harness::await_activation(network, &client, scheduled)
                .wrap_err_with(|| format!("{step} activation"))?;
            for (seat, peer) in network.validators().iter().enumerate() {
                fs::write(
                    output.join(format!("runtime-after-{step}-seat-{seat}.json")),
                    json::to_json_pretty(&peer.client().client().get_runtime_upgrades_json()?)?,
                )?;
            }
        }
        for (seat, peer) in network.validators().iter().enumerate() {
            let route = peer.client().client().get_runtime_upgrades_json()?;
            let active: RootSelectionV1 = json::from_value(route["selection"].clone())
                .wrap_err("decode the active selection")?;
            ensure!(
                active.id()? == selection
                    && active.commitment_profile == profile_id()
                    && schema_digest(&active).map_err(|error| eyre!(error))? == self.schema,
                "seat {seat} does not select the keyed schema genesis signed"
            );
        }
        Ok(Founded {
            change_sets,
            selection,
            schema: hex::encode(self.schema),
            cutover: HEIGHTS[1],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_core::runtime::keyed_state::next_change_set;
    use iroha_crypto::HashOf;
    use iroha_data_model::runtime::lifecycle::{ChangeSetRecordV1, ChangeSetV1};

    fn network(seed: &[u8]) -> NetworkId {
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(seed)))
    }

    fn recorded(change_set: ChangeSetV1) -> (String, ChangeSetRecordV1) {
        (
            hex::encode(change_set.id().unwrap().0),
            ChangeSetRecordV1 {
                change_set,
                status: ChangeSetStatusV1::Scheduled,
                proposed_ms: 1,
                approved_height: 1,
                approved_ms: 1,
                notice: NOTICE,
                support_window_blocks: std::num::NonZeroU64::MIN,
                attestations: Vec::new(),
            },
        )
    }

    /// The two exact change sets the release derives for `plan` on `network`.
    fn genesis_view(plan: &Plan, network: NetworkId) -> RuntimeView {
        let catalog = release_catalog().unwrap();
        let draft = |selection: &RootSelectionV1, step: usize| {
            next_change_set(
                network,
                selection,
                &catalog.definitions,
                HEIGHTS[step],
                plan.qualifications[step],
            )
            .unwrap()
        };
        let kernel = draft(&catalog.baseline, 0);
        let adopted = kernel
            .apply(&catalog.baseline, &catalog.definitions)
            .unwrap()
            .selection;
        let cutover = draft(&adopted, 1);
        RuntimeView {
            selection_id_hex: catalog.baseline_id.to_string(),
            committee: Vec::new(),
            // The route lists change sets by identity, not by height.
            records: vec![recorded(cutover), recorded(kernel)],
        }
    }

    #[test]
    fn each_step_binds_the_whole_artifact_under_its_own_domain() -> Result<()> {
        let plan = Plan::new(b"public evidence")?;
        assert_ne!(plan.qualifications[0], plan.qualifications[1]);
        assert_eq!(
            plan.recipe,
            Plan::new(b"public evidence")?.recipe,
            "the same artifact yields the same signed recipe"
        );
        let other = Plan::new(b"public evidencf")?;
        assert_ne!(plan.recipe, other.recipe);
        assert_eq!(
            plan.schema, other.schema,
            "evidence does not choose the schema"
        );
        for (step, digest) in STEPS.into_iter().zip(plan.qualifications) {
            assert_eq!(digest, qualification(step, b"public evidence"));
        }
        Ok(())
    }

    #[test]
    fn only_both_unsupported_schedules_of_the_signed_recipe_are_accepted() -> Result<()> {
        let plan = Plan::new(b"public evidence")?;
        let root = network(b"root");
        let view = genesis_view(&plan, root);
        let [kernel, cutover] = plan.schedules(root, &view)?;
        assert_eq!(kernel.change_set.effective_height, HEIGHTS[0]);
        assert_eq!(cutover.change_set.predecessor, kernel.change_set.successor);

        assert!(plan.schedules(network(b"other root"), &view).is_err());
        assert!(
            Plan::new(b"other evidence")?
                .schedules(root, &view)
                .is_err()
        );
        let refused = |edit: fn(&mut RuntimeView)| {
            let mut changed = view.clone();
            edit(&mut changed);
            plan.schedules(root, &changed).is_err()
        };
        assert!(refused(|view| view.selection_id_hex = "00".repeat(32)));
        assert!(refused(|view| {
            view.records.pop();
        }));
        assert!(refused(|view| view.records.push(view.records[0].clone())));
        assert!(refused(|view| view.records[0].0 = "00".repeat(32)));
        // An ordinary proposal can only be approved above genesis.
        assert!(refused(|view| view.records[1].1.approved_height = 2));
        assert!(refused(|view| {
            view.records[1].1.status = ChangeSetStatusV1::Activated(HEIGHTS[0]);
        }));
        assert!(refused(|view| view.records[0].1.notice.blocks += 1));
        Ok(())
    }
}
