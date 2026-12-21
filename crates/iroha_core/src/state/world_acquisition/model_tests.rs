//! World aggregate selection and in-place transfer through both acquisition owners.

use super::*;
use iroha_world_tables::is_model_table;
use mv::storage::{Storage, StorageReadOnly};

#[test]
fn model_and_core_slots_keep_authority_and_original_mode() {
    const {
        assert!(is_model_table!(domains));
        assert!(is_model_table!(confidential_policy_transition_counts));
        assert!(is_model_table!(asset_definition_nonzero_holders));
        assert!(!is_model_table!(parameters));
        assert!(!is_model_table!(runtime_generic_artifacts));
    };
    let model = Storage::<u64, u32>::from_iter([(1, 42)]);
    let local = Storage::<u64, u16>::from_iter([(2, 23)]);
    let mut a = OrdinaryAcquisition(model.block_acquisition());
    let mut b = OrdinaryAcquisition(local.block_acquisition());
    InitializeField::<{is_model_table!(confidential_policy_transition_counts)}>::initialize_field(
        &mut a, BlockMode::Ordinary,
    ).unwrap();
    InitializeField::<false>::initialize_field(&mut b, BlockMode::Replace).unwrap();
    let original = a.take_block();
    let replacement = b.take_block();
    assert!(original.belongs_to(&model));
    assert_eq!(original.get(&1), Some(&42));
    assert_eq!(original.mode(), BlockMode::Ordinary);
    assert!(replacement.belongs_to(&local));
    assert_eq!(replacement.mode(), BlockMode::Replace);
    assert_eq!(replacement.get(&2), Some(&23));
}
