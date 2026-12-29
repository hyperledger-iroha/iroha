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
    let [adoption, cutover] =
        <[ChangeSetV1; 2]>::try_from(reconstruct(network(1), &parameter).unwrap()).unwrap();
    assert_eq!(
        adoption.predecessor,
        crate::runtime::founded_selection().unwrap().id().unwrap()
    );
    assert_eq!(adoption.successor, cutover.predecessor);
    assert_eq!(hex::encode(cutover.successor.0), recipe.keyed_selection);
    let alternate = reconstruct(network(2), &parameter).unwrap();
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
        assert!(reconstruct(network(1), &modified).is_err());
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
    assert!(reconstruct(network(1), &foreign).is_err());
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
    let changes = reconstruct(network(1), &parameter).unwrap();
    assert_eq!(changes.len(), 5);
    assert_eq!(changes[..2], reconstruct(network(1), &keyed).unwrap());
    let catalog = crate::runtime::release_catalog().unwrap();
    let mut definitions = ProjectedDefinitions {
        catalog,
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
        assert!(reconstruct(network(1), &modified).is_err(), "case {case}");
    }
}
