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
    let [adoption, cutover] = reconstruct(network(1), &parameter).unwrap();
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
    reject(Json::try_new("x".repeat(1025)).unwrap());
    reject(Json::try_new("foreign recipe").unwrap());
    let foreign = CustomParameter::new(
        "runtime_upgrade_policy_v1".parse().unwrap(),
        original.payload().clone(),
    );
    assert!(reconstruct(network(1), &foreign).is_err());
}
