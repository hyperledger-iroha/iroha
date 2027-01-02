//! Founding intent is network independent. Its scheduled changes never are.

use super::*;

const HEIGHTS: [u64; 2] = [10_000, 20_000];
const QUALIFICATIONS: [[u8; 32]; 2] = [[1; 32], [2; 32]];

fn network(seed: u8) -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new([seed; 32])))
}

#[test]
fn one_recipe_recovers_only_the_exact_founded_steps_for_each_network() {
    let (parameter, schema) = genesis_recipe(HEIGHTS, QUALIFICATIONS).unwrap();
    assert_eq!(
        genesis_recipe(HEIGHTS, QUALIFICATIONS).unwrap(),
        (parameter.clone(), schema)
    );
    let recipe: Recipe = norito::json::from_str(parameter.payload().get()).unwrap();
    assert_eq!(recipe.schema, hex::encode(schema));
    let [adoption, cutover] = <[ChangeSetV1; 2]>::try_from(
        reconstruct(network(1), FoundingRoot::Baseline, &parameter).unwrap(),
    )
    .unwrap();
    assert_eq!(
        adoption.predecessor,
        crate::runtime::founded_selection().unwrap().id().unwrap()
    );
    assert_eq!(adoption.successor, cutover.predecessor);
    assert_eq!(hex::encode(cutover.successor.0), recipe.keyed_selection);
    let alternate = reconstruct(network(2), FoundingRoot::Baseline, &parameter).unwrap();
    for (i, change) in [adoption, cutover].into_iter().enumerate() {
        assert_eq!(change.network, network(1));
        assert_eq!(change.effective_height, HEIGHTS[i]);
        assert_eq!(change.qualification, QUALIFICATIONS[i]);
        assert_ne!(change.id().unwrap(), alternate[i].id().unwrap());
        assert_eq!(change.successor, alternate[i].successor);
    }
}

#[test]
fn invalid_heights_and_unqualified_steps_fail_before_signing() {
    for heights in [[0, 2], [2, 3], [8, 8], [9, 8], [10, u64::MAX]] {
        assert!(genesis_recipe(heights, QUALIFICATIONS).is_err());
    }
    for qualifications in [[[0; 32], [2; 32]], [[1; 32], [0; 32]], [[3; 32]; 2]] {
        assert!(genesis_recipe(HEIGHTS, qualifications).is_err());
    }
}

#[test]
fn mismatched_selections_schema_and_noncanonical_payloads_fail_closed() {
    let (original, _) = genesis_recipe(HEIGHTS, QUALIFICATIONS).unwrap();
    let reject = |payload| {
        let modified = CustomParameter::new(original.id().clone(), payload);
        assert!(reconstruct(network(1), FoundingRoot::Baseline, &modified).is_err());
    };
    let mutate: [fn(&mut Recipe); 7] = [
        |recipe| recipe.baseline = "00".repeat(32),
        |recipe| recipe.kernel_selection = "00".repeat(32),
        |recipe| recipe.keyed_selection = "00".repeat(32),
        |recipe| recipe.schema = "00".repeat(32),
        |recipe| recipe.kernel_qualification = "ab".repeat(31),
        |recipe| recipe.cutover_qualification = "AB".repeat(32),
        |recipe| recipe.cutover_height = recipe.kernel_height,
    ];
    for change in mutate {
        let mut recipe: Recipe = norito::json::from_str(original.payload().get()).unwrap();
        change(&mut recipe);
        reject(Json::try_new(&recipe).unwrap());
    }
    reject(Json::try_new("x".repeat(MAX_BYTES + 1)).unwrap());
    reject(Json::try_new("foreign recipe").unwrap());
    let foreign = CustomParameter::new(
        "runtime_upgrade_policy_v1".parse().unwrap(),
        original.payload().clone(),
    );
    assert!(reconstruct(network(1), FoundingRoot::Baseline, &foreign).is_err());
}

const STOCK: StockFounding = StockFounding {
    heights: [30_000, 40_000, 50_000],
    qualifications: [[3; 32], [4; 32], [5; 32]],
};

/// The optional steps are the release's own lifecycle and migration drafts, in order. They
/// leave the two keyed steps untouched and end on the selection that serves the Stock profile.
#[test]
fn stock_steps_follow_the_unchanged_keyed_steps_and_select_the_race_profile() {
    let (keyed, keyed_schema) = genesis_recipe(HEIGHTS, QUALIFICATIONS).unwrap();
    assert!(!keyed.payload().get().contains("stock"));
    let (parameter, schema) = genesis_recipe_with(HEIGHTS, QUALIFICATIONS, Some(STOCK)).unwrap();
    assert!(parameter.payload().get().len() <= MAX_BYTES);
    assert_ne!(schema, keyed_schema);
    let changes = reconstruct(network(1), FoundingRoot::Baseline, &parameter).unwrap();
    assert_eq!(changes.len(), 5);
    assert_eq!(
        changes[..2],
        reconstruct(network(1), FoundingRoot::Baseline, &keyed).unwrap()
    );
    let catalog = crate::runtime::release_catalog().unwrap();
    let mut definitions = ProjectedDefinitions {
        catalog,
        foundation: None,
        added: BTreeMap::new(),
    };
    let mut selection = catalog.baseline.clone();
    for (i, change) in changes.iter().enumerate() {
        assert!(!stock_replay::selected(&selection));
        let (height, qualification) = if i < 2 {
            (HEIGHTS[i], QUALIFICATIONS[i])
        } else {
            (STOCK.heights[i - 2], STOCK.qualifications[i - 2])
        };
        assert_eq!(
            (
                change.network,
                change.effective_height,
                change.qualification
            ),
            (network(1), height, qualification)
        );
        let applied = change.apply(&selection, &definitions).unwrap();
        assert_eq!(catalog.unsupported(&applied.selection), None);
        definitions.added.extend(applied.published);
        selection = applied.selection;
    }
    assert!(stock_replay::selected(&selection));
    assert!(catalog.supports_lifecycle_bindings(&selection));
    assert_eq!(schema_digest(&selection).unwrap(), schema);
}

#[test]
fn unordered_unqualified_or_altered_stock_steps_fail_closed() {
    let draft = |stock| genesis_recipe_with(HEIGHTS, QUALIFICATIONS, Some(stock));
    for heights in [
        [HEIGHTS[1], 40_000, 50_000],
        [30_000, 30_000, 50_000],
        [30_000, 40_000, 40_000],
        [30_000, 40_000, u64::MAX],
    ] {
        assert!(draft(StockFounding { heights, ..STOCK }).is_err());
    }
    for qualifications in [
        [[0; 32], [4; 32], [5; 32]],
        [[3; 32], [3; 32], [5; 32]],
        [QUALIFICATIONS[0], [4; 32], [5; 32]],
        [[3; 32], [4; 32], QUALIFICATIONS[1]],
    ] {
        assert!(
            draft(StockFounding {
                qualifications,
                ..STOCK
            })
            .is_err()
        );
    }
    let (original, _) = draft(STOCK).unwrap();
    let mutate: [fn(&mut Recipe); 6] = [
        |recipe| recipe.stock = None,
        |recipe| recipe.stock.as_mut().unwrap().lifecycle_selection = "00".repeat(32),
        |recipe| recipe.stock.as_mut().unwrap().start_selection = "00".repeat(32),
        |recipe| recipe.stock.as_mut().unwrap().cutover_selection = "00".repeat(32),
        |recipe| recipe.stock.as_mut().unwrap().cutover_qualification = "AB".repeat(32),
        // The cutover selection records its height. A signed plan names both consistently.
        |recipe| recipe.stock.as_mut().unwrap().cutover_height += 1,
    ];
    for (case, change) in mutate.into_iter().enumerate() {
        let mut recipe: Recipe = norito::json::from_str(original.payload().get()).unwrap();
        change(&mut recipe);
        let modified = CustomParameter::new(original.id().clone(), Json::try_new(&recipe).unwrap());
        assert!(
            reconstruct(network(1), FoundingRoot::Baseline, &modified).is_err(),
            "case {case}"
        );
    }
}

/// Exercise each proposed step against *only* the rows the real foundation
/// publishes. Stock can project native owners onto migrated storage, but cannot
/// change the module behind any of the signed application's existing wires.
#[test]
fn taira_cars_projects_all_six_steps_from_exact_founding_rows() {
    let foundation = taira_foundation().unwrap();
    let catalog = crate::runtime::release_catalog().unwrap();
    assert_eq!(
        foundation.parameter,
        catalog::sccp_testnets_private_payments_mldsa_polls_tokens_genesis_parameter_v1().unwrap()
    );
    let (parameter, schema) =
        taira_stock_genesis_recipe(HEIGHTS, QUALIFICATIONS, STOCK, 60_000, [6; 32]).unwrap();
    assert!(parameter.payload().get().len() <= MAX_BYTES);
    let recipe: Recipe = norito::json::from_str(parameter.payload().get()).unwrap();
    assert_eq!(recipe.baseline, hex::encode(foundation.identity.0));
    assert_ne!(foundation.selection, catalog.baseline);
    let changes = reconstruct(network(1), FoundingRoot::TairaCars, &parameter).unwrap();
    let other = reconstruct(network(2), FoundingRoot::TairaCars, &parameter).unwrap();
    assert_eq!(changes.len(), 6);
    let retirement = recipe.stock.as_ref().unwrap().retire.as_ref().unwrap();
    assert_eq!(retirement.selection, hex::encode(changes[5].successor.0));
    let mut selection = foundation.selection.clone();
    let mut published = foundation.definitions.clone();
    for (i, change) in changes.iter().enumerate() {
        assert_eq!(change.predecessor, selection.id().unwrap());
        assert_eq!(change.network, network(1));
        assert_eq!(change.effective_height, (i as u64 + 1) * 10_000);
        assert_eq!(change.qualification, [i as u8 + 1; 32]);
        assert_ne!(change.id().unwrap(), other[i].id().unwrap());
        assert_eq!(change.successor, other[i].successor);
        let applied = change.apply(&selection, &published).unwrap();
        published.extend(applied.published);
        let next = applied.selection;
        next.check_closure(&published).unwrap();
        super::super::validate_transition_with_definitions(&selection, &next, &published).unwrap();
        assert_eq!(next.id().unwrap(), change.successor);
        assert_eq!(catalog.unsupported(&next), None);
        assert_eq!(super::super::selected(&next), i >= 1);
        assert_eq!(
            crate::runtime::migration::lifecycle_installed(&next),
            i >= 2
        );
        assert_eq!(
            crate::runtime::attestation::release_support_with_definitions(
                catalog, &next, &published
            )
            .unwrap(),
            crate::runtime::attestation::ReleaseSupport::Supported,
        );
        assert_eq!(stock_replay::selected(&next), i >= 4);
        assert!(crate::runtime::application_polls_enabled(&next).unwrap());
        assert!(catalog::single_rebind::mldsa_poll_owner(&next).unwrap());
        assert!(catalog::single_rebind::preserves_poll_foundation(&selection, &next).unwrap());
        for binding in &foundation.selection.bindings {
            let index = next
                .bindings
                .binary_search_by(|b| b.wire_id.cmp(&binding.wire_id))
                .unwrap();
            let successor = &next.bindings[index];
            assert_eq!(binding.interface, successor.interface);
            assert_eq!(
                catalog.native_module(&binding.implementation),
                catalog.native_module(&successor.implementation),
                "wire {} at step {i}",
                binding.wire_id,
            );
        }
        selection = next;
    }
    assert_eq!(schema_digest(&selection).unwrap(), schema);
    assert_eq!(recipe.schema, hex::encode(schema));
}

/// The old migration still binds the services profile after CutOver. Changing
/// the profile is valid only after retiring that migration and its old storage.
#[test]
fn taira_stock_cutover_blocks_parliament_until_retirement() {
    use catalog::{CatalogError, additions::PARLIAMENT_ANONYMOUS, parliament_runtime_enactment};
    use iroha_data_model::runtime::definition::SelectionError;

    let foundation = taira_foundation().unwrap();
    let catalog = crate::runtime::release_catalog().unwrap();
    let (parameter, _) =
        taira_stock_genesis_recipe(HEIGHTS, QUALIFICATIONS, STOCK, 60_000, [6; 32]).unwrap();
    let plan = reconstruct(network(1), FoundingRoot::TairaCars, &parameter).unwrap();
    let mut selection = foundation.selection.clone();
    let mut published = foundation.definitions.clone();
    for change in plan.iter().take(5) {
        let applied = change.apply(&selection, &published).unwrap();
        selection = applied.selection;
        published.extend(applied.published);
    }
    let (migration, _) = catalog
        .migration_definition(stock_replay::MIGRATION, &selection)
        .unwrap();
    assert!(stock_replay::selected(&selection));
    assert!(selection.active.contains(&migration));
    let parliament = |root: &RootSelectionV1, known: &BTreeMap<_, _>| {
        catalog.activation(
            PARLIAMENT_ANONYMOUS.module,
            root,
            known,
            network(1),
            70_000,
            [7; 32],
        )
    };
    assert!(matches!(
        parliament(&selection, &published),
        Err(CatalogError::Selection(SelectionError::ForeignServices(id))) if id == migration
    ));

    let retire = catalog
        .migration_step(
            stock_replay::MIGRATION,
            MigrationStep::Retire,
            &selection,
            &published,
            network(1),
            60_000,
            [6; 32],
        )
        .unwrap();
    assert_eq!(plan[5], retire);
    let applied = retire.apply(&selection, &published).unwrap();
    published.extend(applied.published);
    let retired = applied.selection;
    assert!(!retired.active.contains(&migration));
    let elected = parliament(&retired, &published)
        .unwrap()
        .apply(&retired, &published)
        .unwrap();
    published.extend(elected.published);
    let successor = elected.selection;
    successor.check_closure(&published).unwrap();
    super::super::validate_transition_with_definitions(&retired, &successor, &published).unwrap();
    assert_ne!(
        schema_digest(&successor).unwrap(),
        schema_digest(&retired).unwrap()
    );
    assert_eq!(catalog.unsupported(&successor), None);
    assert!(
        !successor
            .installed_storage
            .contains(&catalog.world_storage["world.game_sessions"])
    );
    assert!(stock_replay::selected(&successor));
    assert!(crate::runtime::application_polls_enabled(&successor).unwrap());
    assert!(catalog::single_rebind::mldsa_poll_owner(&successor).unwrap());
    assert!(catalog::single_rebind::preserves_poll_foundation(&retired, &successor).unwrap());
    parliament_runtime_enactment::require_production_support(&successor).unwrap();
}

/// Print the selection after each founding step and after the opening of Parliament, and the
/// identities that applications pin at the three resting points. Neither the evidence of a step
/// nor the network changes a selection. A height changes only the selection after the cutover of
/// the Stock migration, which restricts the migration from that height on until it retires, and
/// the selection after the opening of Parliament, which closes timed-OVN admission at its height.
#[test]
fn taira_step_identities() {
    use catalog::additions::{MLDSA_THRESHOLD_POLLS, PARLIAMENT_ANONYMOUS};

    const STEPS: [&str; 7] = [
        "race_1",
        "race_2",
        "race_3",
        "race_4",
        "race_5",
        "retire",
        "parliament",
    ];
    let foundation = taira_foundation().unwrap();
    let catalog = crate::runtime::release_catalog().unwrap();
    let walk = |seed: u8, heights: [u64; 6], opening: u64| -> Vec<RootSelectionV1> {
        let evidence = |step: u8| [seed + step; 32];
        let stock = StockFounding {
            heights: [heights[2], heights[3], heights[4]],
            qualifications: [evidence(3), evidence(4), evidence(5)],
        };
        let (parameter, _) = taira_stock_genesis_recipe(
            [heights[0], heights[1]],
            [evidence(1), evidence(2)],
            stock,
            heights[5],
            evidence(6),
        )
        .unwrap();
        let mut selection = foundation.selection.clone();
        let mut published = foundation.definitions.clone();
        let mut walked = vec![selection.clone()];
        for change in reconstruct(network(seed), FoundingRoot::TairaCars, &parameter).unwrap() {
            let applied = change.apply(&selection, &published).unwrap();
            selection = applied.selection;
            published.extend(applied.published);
            walked.push(selection.clone());
        }
        let elected = catalog
            .activation(
                PARLIAMENT_ANONYMOUS.module,
                &selection,
                &published,
                network(seed),
                opening,
                evidence(7),
            )
            .unwrap()
            .apply(&selection, &published)
            .unwrap();
        walked.push(elected.selection);
        walked
    };
    let walked = walk(0, [26, 50, 74, 98, 122, 146], 170);
    assert_eq!(walked.len(), STEPS.len() + 1);
    println!("[STEPS]");
    for (name, selection) in STEPS.iter().zip(&walked[1..]) {
        println!("{name}={}", hex::encode(selection.id().unwrap().0));
    }
    for (name, at) in [("founding", 0), ("retire", 6), ("parliament", 7)] {
        println!("[{name}]");
        catalog::print_selection_identities(&walked[at], MLDSA_THRESHOLD_POLLS);
    }
    println!("[end]");
    let earlier = walk(40, [26, 50, 74, 98, 122, 146], 151);
    println!(
        "parliament_at_151={}",
        hex::encode(earlier[7].id().unwrap().0)
    );
    for (other, cutover, opening) in [
        (walk(40, [26, 50, 74, 98, 122, 146], 170), 122, 170),
        (earlier, 122, 151),
        (walk(40, [30, 60, 90, 120, 150, 180], 1_000), 150, 1_000),
    ] {
        for (place, (first, second)) in walked.iter().zip(&other).enumerate() {
            assert_eq!(
                first.id().unwrap() == second.id().unwrap(),
                (place != 5 || cutover == 122) && (place != 7 || opening == 170),
                "after step {place} with the cutover at {cutover} and the opening at {opening}"
            );
        }
    }
}

#[test]
fn taira_retirement_requires_its_own_window_qualification_and_exact_successor() {
    let draft =
        |height, digest| taira_stock_genesis_recipe(HEIGHTS, QUALIFICATIONS, STOCK, height, digest);
    for height in [0, 50_000, 50_001, u64::MAX] {
        assert!(draft(height, [6; 32]).is_err());
    }
    for repeated in 0..=5 {
        assert!(draft(50_002, [repeated; 32]).is_err());
    }
    let (cars, _) = draft(50_002, [6; 32]).unwrap();
    let reject = |change: fn(&mut StockRecipe)| {
        let mut recipe: Recipe = norito::json::from_str(cars.payload().get()).unwrap();
        change(recipe.stock.as_mut().unwrap());
        let altered = CustomParameter::new(cars.id().clone(), Json::try_new(&recipe).unwrap());
        assert!(reconstruct(network(1), FoundingRoot::TairaCars, &altered).is_err());
    };
    reject(|stock| stock.retire = None);
    reject(|stock| stock.retire.as_mut().unwrap().height = stock.cutover_height + 1);
    reject(|stock| {
        stock.retire.as_mut().unwrap().qualification = stock.start_qualification.clone()
    });
    reject(|stock| stock.retire.as_mut().unwrap().selection = stock.cutover_selection.clone());
    reject(|stock| stock.retire.as_mut().unwrap().qualification = "AB".repeat(32));
}

#[test]
fn taira_and_baseline_intents_are_not_interchangeable_or_truncatable() {
    let (cars, _) =
        taira_stock_genesis_recipe(HEIGHTS, QUALIFICATIONS, STOCK, 60_000, [6; 32]).unwrap();
    let (plain, _) = genesis_recipe_with(HEIGHTS, QUALIFICATIONS, Some(STOCK)).unwrap();
    assert!(reconstruct(network(1), FoundingRoot::Baseline, &cars).is_err());
    assert!(reconstruct(network(1), FoundingRoot::TairaCars, &plain).is_err());
    let mut altered: Recipe = norito::json::from_str(plain.payload().get()).unwrap();
    altered.baseline = hex::encode(taira_foundation().unwrap().identity.0);
    let forged = CustomParameter::new(cars.id().clone(), Json::try_new(&altered).unwrap());
    assert!(reconstruct(network(1), FoundingRoot::TairaCars, &forged).is_err());
    let mut truncated: Recipe = norito::json::from_str(cars.payload().get()).unwrap();
    truncated.stock = None;
    let incomplete = CustomParameter::new(cars.id().clone(), Json::try_new(&truncated).unwrap());
    assert!(reconstruct(network(1), FoundingRoot::TairaCars, &incomplete).is_err());
    let mut bad = STOCK;
    bad.qualifications[2] = QUALIFICATIONS[1];
    assert!(taira_stock_genesis_recipe(HEIGHTS, QUALIFICATIONS, bad, 60_000, [6; 32]).is_err());
}
