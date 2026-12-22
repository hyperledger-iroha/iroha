//! World aggregate selection and in-place transfer through both acquisition owners.

use super::*;
use iroha_world_tables::is_model_table;
use mv::storage::{Storage, StorageReadOnly};

#[test]
fn model_and_local_writers_recover_together_before_publishing() {
    use super::super::block_field::StorageField;

    struct Fields<'a> {
        confidential_policy_transition_counts: StorageField<'a, u64, u32>,
        local: StorageField<'a, u64, u16>,
    }

    let model = Storage::<u64, u32>::from_iter([(1, 10)]);
    let local = Storage::<u64, u16>::from_iter([(2, 20)]);
    let mut fields = Fields {
        confidential_policy_transition_counts: BlockField::new(model.block()),
        local: BlockField::new(local.block()),
    };
    fields.confidential_policy_transition_counts.insert(1, 11);
    fields.local.insert(2, 21);
    let id = fields
        .confidential_policy_transition_counts
        .publication_identity();
    fields
        .confidential_policy_transition_counts
        .begin_suspension();
    fields.local.begin_suspension();
    fields
        .confidential_policy_transition_counts
        .finish_suspension();
    fields.local.finish_suspension();

    // Exercise both arms in the same order as the real aggregate inventory.
    macro_rules! both {
        ($fields:ident, $table:ident, $other:ident) => {{
            world_field_operation!(
                $fields.confidential_policy_transition_counts,
                $table,
                $other
            );
            world_field_operation!($fields.local, $table, $other);
        }};
    }
    for attempt in 0..2 {
        fields
            .confidential_policy_transition_counts
            .retire_suspension_cleanup();
        fields.local.retire_suspension_cleanup();
        fields
            .confidential_policy_transition_counts
            .install_suspended_resumption(&model);
        fields.local.install_suspended_resumption(&local);
        let held = (attempt == 0).then(|| local.block());
        world_field_operation!(
            fields.confidential_policy_transition_counts,
            try_resume_table,
            try_resume
        )
        .unwrap();
        let result = world_field_operation!(fields.local, try_resume_table, try_resume);
        if attempt == 0 {
            assert!(matches!(
                result,
                Err(mv::PublicationPreparationError::Busy(_))
            ));
            fields
                .confidential_policy_transition_counts
                .recover_resumption();
            fields.local.recover_resumption();
            drop(held);
            assert_eq!(model.view().get(&1), Some(&10));
        } else {
            result.unwrap();
            fields
                .confidential_policy_transition_counts
                .finish_resumption();
            fields.local.finish_resumption();
        }
    }
    assert_eq!(
        fields
            .confidential_policy_transition_counts
            .publication_identity(),
        id
    );
    assert_eq!(
        fields.confidential_policy_transition_counts.get(&1),
        Some(&11)
    );
    fields.confidential_policy_transition_counts.begin_freeze();
    fields.local.begin_freeze();
    fields.confidential_policy_transition_counts.finish_freeze();
    fields.local.finish_freeze();
    both!(
        fields,
        recover_installed_table,
        recover_installed_frozen_publication
    );
    for attempt in 0..2 {
        fields
            .confidential_policy_transition_counts
            .retire_frozen_cleanup();
        fields.local.retire_frozen_cleanup();
        fields
            .confidential_policy_transition_counts
            .install_frozen_publication(&model)
            .unwrap();
        fields.local.install_frozen_publication(&local).unwrap();
        world_field_operation!(
            fields.confidential_policy_transition_counts,
            try_prepare_frozen_table,
            try_prepare_frozen_publication
        )
        .unwrap();
        world_field_operation!(
            fields.local,
            try_prepare_frozen_table,
            try_prepare_frozen_publication
        )
        .unwrap();
        if attempt == 0 {
            both!(
                fields,
                recover_installed_table,
                recover_installed_frozen_publication
            );
            assert_eq!(model.view().get(&1), Some(&10));
            assert_eq!(local.view().get(&2), Some(&20));
        } else {
            both!(fields, publish_table, publish_prepared);
        }
    }
    drop(fields);
    assert_eq!(model.view().get(&1), Some(&11));
    assert_eq!(local.view().get(&2), Some(&21));

    let mut fields = Fields {
        confidential_policy_transition_counts: BlockField::new(model.block_and_revert()),
        local: BlockField::new(local.block_and_revert()),
    };
    both!(fields, prepare_attached_table, prepare_publication);
    both!(fields, publish_table, publish_prepared);
    drop(fields);
    assert_eq!(model.view().get(&1), Some(&10));
    assert_eq!(local.view().get(&2), Some(&20));
}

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
