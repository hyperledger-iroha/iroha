// Nested calls to stored code with an ABI this release does not implement.
mod nested_unknown_abi_tests {
    use super::*;

    const CALLER: &str = r"
seiyaku UnknownAbiCaller { view fn main() authorize(anyone) -> int { return 0; } }
";
    const CALLEE: &str = r"
seiyaku UnknownAbiCallee { permission AssetOps;
  state StateMap<int, int> Applied;
  kotoage fn work() authorize(AssetOps) -> int {
    Applied[1] = 1;
    return 7;
  }
}
";

    /// Bind `contract` to its own program under an ABI hash that no release has.
    fn replace_abi(state: &State, contract: &ContractAddress) {
        let mut world = state.world.block();
        let old = *world.contract_instances.get(contract).unwrap();
        let old = ContractArtifactId::new(DataSpaceId::UNIVERSAL, old);
        let mut bytes = world.contract_code.get(&old).unwrap().clone();
        bytes[ivm_abi::metadata::HEADER_ABI_HASH_OFFSET..ivm_abi::metadata::HEADER_SIZE].fill(0x5e);
        let mut manifest = world.contract_manifests.get(&old).unwrap().clone();
        let hash = ivm::contract_code_hash(&bytes);
        manifest.code_hash = Some(hash);
        let id = ContractArtifactId::new(DataSpaceId::UNIVERSAL, hash);
        world.contract_code.insert(id, bytes);
        world.contract_manifests.insert(id, manifest);
        world.contract_instances.insert(contract.clone(), hash);
        let binding = world.contract_subject_bindings.get_mut(contract).unwrap();
        binding.lifecycle.active_code_hash = Some(hash);
        binding.lifecycle.retained_code_hash = Some(hash);
        world.commit();
    }

    #[test]
    fn a_nested_call_to_code_with_an_unknown_abi_runs_nothing() {
        let authority = fixture_account("alice");
        let state = contract_test_state(&authority);
        let caller = install_contract(&state, &authority, CALLER, 0);
        let callee = install_contract(&state, &authority, CALLEE, 1);
        grant_asset_ops_to_account(&state, &authority, &caller.subject_id());
        install_nested_dispatch_fixture(&state, &authority, &caller);
        let run = || {
            dispatch_call_contract_syscall(
                &state,
                &authority,
                &caller,
                &callee,
                "work",
                &Json::new(()),
                1_000_000,
            )
        };
        // The same program runs under its own header, also from a warm cache.
        for _ in 0..2 {
            let (result, _, overlay, _) = run();
            result.unwrap();
            assert_eq!(overlay.len(), 1);
        }
        replace_abi(&state, &callee);
        let refuse = || {
            let (result, parent, overlay, target) = run();
            assert!(overlay.is_empty());
            assert_eq!(parent.register(10), target, "no return value");
            (format!("{:?}", result.unwrap_err()), parent.remaining_gas())
        };
        // Repeated calls find nothing prepared: the same error and the same gas.
        assert_eq!(refuse(), refuse());
    }
}
