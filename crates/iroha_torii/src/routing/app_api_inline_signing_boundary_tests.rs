use super::*;
#[test]
fn mutation_and_query_dtos_do_not_deserialize_private_keys() {
    macro_rules! assert_private_key_rejected {
            ($dto:ty) => {
                assert!(
                    norito::json::from_str::<$dto>(
                        r#"{"private_key":"ed01200000000000000000000000000000000000000000000000000000000000000000"}"#,
                    )
                    .is_err(),);
            };
        }
    assert_private_key_rejected!(ZkVkRegisterDto);
    assert_private_key_rejected!(ZkVkUpdateDto);
    assert_private_key_rejected!(ProofFindByIdQueryDto);
    assert_private_key_rejected!(SetContractAliasDto);
    assert_private_key_rejected!(ContractCallDto);
    assert_private_key_rejected!(MultisigProposeDto);
    assert_private_key_rejected!(MultisigApproveDto);
    assert_private_key_rejected!(MultisigContractCallProposeDto);
    assert_private_key_rejected!(MultisigContractCallApproveDto);
    assert_private_key_rejected!(MultisigCancelRequestDto);
    assert_private_key_rejected!(SubscriptionPlanCreateDto);
    assert_private_key_rejected!(SubscriptionUsageRequestDto);
    assert_private_key_rejected!(SpaceDirectoryManifestPublishDto);
    assert_private_key_rejected!(SpaceDirectoryManifestRevokeDto);
}
