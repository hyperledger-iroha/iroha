//! Execute the exact CBSI source through admitted native fixtures and typed nested calls.
//! These local emissions are diagnostic evidence, not certified network settlement evidence.
use super::*;

const SOURCE: &str = include_str!("cbsi_mint_request.ko");
const SOURCE_SHA256: &str = "1d92cbb5290061d885ed16a1a94692f8b558534648109f032722334297d116e9";
const CREATED: u64 = 1_800_000_000_000;
const TTL: u64 = 60_000;

fn invoke(
    host: &mut WsvHost,
    authority: &ContractAddress,
    target: &ContractAddress,
    selector: &str,
    payload: njson::Value,
) -> Result<u64, VMError> {
    let mut vm = caller(host, authority);
    vm.set_gas_limit(100_000_000);
    let artifact = host.contract_fixture(target).unwrap();
    let ordinal = artifact
        .contract_interface()
        .entrypoints
        .iter()
        .position(|entry| entry.name == selector)
        .unwrap();
    let entry = &artifact.contract_interface().entrypoints[ordinal];
    let schema = entry.argument_schema.as_ref().unwrap();
    let result_words = entry.return_schema.as_ref().unwrap().word_count().unwrap();
    let record =
        ivm_abi::arguments::encode_argument_record_from_json(schema, &Json::from(payload)).unwrap();
    let prepared =
        crate::prepare_argument_record_with_gas_limit(schema, Arc::from(record), u64::MAX).unwrap();
    prepared.precharge_vm(&mut vm).unwrap();
    prepared
        .install_call_arguments(&mut vm, result_words)
        .unwrap();
    let (arguments, words, result) = (vm.register(10), vm.register(11), vm.register(12));
    let binding = ContractCallBindingV1 {
        code_hash: artifact.code_hash(),
        entrypoint: ordinal as u32,
    };
    let address = vm
        .alloc_host_tlv(
            &crate::pointer_abi::encode_tlv(PointerType::Blob, target.as_ref().as_bytes()).unwrap(),
        )
        .unwrap();
    let binding = vm
        .alloc_host_tlv(
            &crate::pointer_abi::encode_tlv(PointerType::NoritoBytes, &binding.to_bytes().unwrap())
                .unwrap(),
        )
        .unwrap();
    for (index, value) in [
        address,
        binding,
        arguments,
        words,
        result,
        result_words as u64,
    ]
    .into_iter()
    .enumerate()
    {
        vm.set_register(10 + index, value);
    }
    host.syscall(syscalls::SYSCALL_CALL_CONTRACT, &mut vm)
}

struct Fixture {
    host: WsvHost,
    maker: ContractAddress,
    checker: ContractAddress,
    mint: ContractAddress,
    asset: AssetDefinitionId,
}
impl Fixture {
    fn new() -> Self {
        assert_eq!(
            hex::encode(Sha256::digest(SOURCE.as_bytes())),
            SOURCE_SHA256
        );
        let owner = test_account_id(
            "ed012059C8A4DA1EBB5380F74ABA51F502714652FDCCE9611FAFB9904E4A3C4D382774",
            "fixture",
        );
        let mut host = WsvHost::new_with_subject(MockWorldStateView::new(), owner.clone());
        let maker = install(
            &mut host,
            101,
            "seiyaku Maker { kotoage fn main() authorize(anyone) {} }",
        );
        let checker = install(
            &mut host,
            102,
            "seiyaku Checker { kotoage fn main() authorize(anyone) {} }",
        );
        let mint = install_for_profile(
            &mut host,
            103,
            SOURCE,
            crate::HostProfileV1::ExecutionHeaderClock,
        );
        host.register_account_alias("cbdc@pob.cbsi".into(), maker.subject_id())
            .unwrap();
        host.register_account_alias("banking@cbsi".into(), checker.subject_id())
            .unwrap();
        for (authority, permission) in [
            (&maker, "CanInvokeContractEntrypoint"),
            (&checker, "AssetManager"),
        ] {
            host.wsv.grant_permission(
                &authority.subject_id(),
                PermissionToken::ContractPermission {
                    contract: mint.clone(),
                    permission: permission.parse().unwrap(),
                },
            );
        }
        let asset: AssetDefinitionId = "7ZepsJTHCVLKsrFFNZGSRGZgvBhv".parse().unwrap();
        host.wsv
            .grant_permission(&owner, PermissionToken::RegisterAssetDefinition);
        assert!(host.wsv.register_asset_definition_with_spec(
            &owner,
            asset.clone(),
            "CBSI mint clock fixture".into(),
            NumericSpec::unconstrained(),
            Mintable::Infinitely
        ));
        host.wsv.grant_permission(
            &mint.subject_id(),
            PermissionToken::MintAsset(asset.clone()),
        );
        Self {
            host,
            maker,
            checker,
            mint,
            asset,
        }
    }
    fn create(&mut self, logical_ms: u64) -> Result<u64, VMError> {
        self.host.set_current_time_ms(logical_ms);
        invoke(
            &mut self.host,
            &self.maker,
            &self.mint,
            "create_mint_request",
            norito::json!({
                "proposal_id": "clock_request", "creation_multisig_alias_fqn": "0x6362646340706f622e63627369",
                "to_account": self.maker.subject_id().to_string(), "asset_definition": self.asset.to_string(),
                "amount": "25", "ttl_ms": TTL.to_string()
            }),
        )
    }
    fn finalize(&mut self, header_ms: u64, logical_ms: u64) -> Result<u64, VMError> {
        self.host.set_execution_header_time_ms(header_ms);
        self.host.set_current_time_ms(logical_ms);
        invoke(
            &mut self.host,
            &self.checker,
            &self.mint,
            "finalize_mint_request",
            norito::json!({"proposal_id": "clock_request"}),
        )
    }
    fn assert_event(&mut self, name: &str, finalized_ms: u64) {
        let events = self.host.drain_contract_events();
        assert_eq!(events.len(), 1);
        let event = &events[0];
        assert_eq!(event.name().as_ref(), name);
        assert_eq!(event.contract(), &self.mint);
        let descriptor = self
            .host
            .contract_fixture(&self.mint)
            .unwrap()
            .contract_interface()
            .events
            .iter()
            .find(|event| event.name.as_ref() == name)
            .unwrap();
        let iroha_data_model::smart_contract::entrypoint::EntrypointValueTypeNodeV1::Struct(root) =
            &descriptor.payload_type.nodes[0]
        else {
            panic!("mint emission must retain its compiler-authenticated struct descriptor");
        };
        assert_eq!(root.name, format!("MintRequestProposal::{name}"));
        assert_eq!(
            root.fields,
            [
                "proposal_id",
                "creation_account",
                "approval_account",
                "creation_multisig_alias_fqn",
                "asset_definition",
                "to_account",
                "amount",
                "status",
                "created_at_ms",
                "expires_at_ms",
                "finalized_at_ms",
                "canceled_at_ms",
            ]
        );
        let rendered = crate::value_record::render_entrypoint_return_record(
            &descriptor.payload_type,
            event.payload(),
        )
        .unwrap();
        assert_eq!(
            rendered,
            norito::json!({
                "proposal_id": "clock_request", "creation_account": self.maker.subject_id().to_string(),
                "approval_account": self.checker.subject_id().to_string(),
                "creation_multisig_alias_fqn": "0x6362646340706f622e63627369", "asset_definition": self.asset.to_string(),
                "to_account": self.maker.subject_id().to_string(), "amount": "25",
                "status": if finalized_ms == 0 { "1" } else { "2" }, "created_at_ms": CREATED.to_string(),
                "expires_at_ms": (CREATED + TTL).to_string(), "finalized_at_ms": finalized_ms.to_string(), "canceled_at_ms": "0"
            })
        );
    }
    fn balance(&self) -> Quantity {
        self.host
            .wsv
            .balance(self.maker.subject_id(), self.asset.clone())
    }
}

#[test]
fn exact_mint_source_uses_header_deadline_and_commits_one_terminal_mint() {
    for creation_logical in [CREATED - 1_000_000, CREATED + 1_000_000] {
        let mut fixture = Fixture::new();
        fixture.host.set_execution_header_time_ms(CREATED);
        fixture.create(creation_logical).unwrap();
        fixture.assert_event("MintRequestCreated", 0);
        assert_eq!(fixture.balance(), Quantity::zero());
        let pending = fixture.host.checkpoint_state();
        let state = fixture.host.wsv.state_overlay.clone();
        // Caller-chosen old/future times cannot reopen an expired request. Check the
        // exclusive boundary and a later header, retaining pending state and no event.
        for header in [CREATED + TTL, CREATED + TTL + 1] {
            for logical in [CREATED - 1_000_000, CREATED + 10 * TTL] {
                let error = fixture.finalize(header, logical).unwrap_err();
                assert!(
                    matches!(
                        error.as_unmetered(),
                        VMError::ContractAbort { code: 2607, .. }
                    ),
                    "{error:?}"
                );
                assert_eq!(fixture.balance(), Quantity::zero());
                assert_eq!(fixture.host.wsv.state_overlay, state);
                assert!(fixture.host.drain_contract_events().is_empty());
            }
        }
        // The same retained request succeeds strictly before its true header deadline,
        // even with a signer clock beyond expiry; a second finalization cannot mint again.
        fixture.host.restore_state(&pending).unwrap();
        fixture
            .finalize(CREATED + TTL - 1, CREATED + 10 * TTL)
            .unwrap();
        fixture.assert_event("MintRequestFinalized", CREATED + TTL - 1);
        assert_eq!(fixture.balance(), Quantity::from(25_u64));
        let terminal = fixture.host.wsv.state_overlay.clone();
        assert!(fixture.finalize(CREATED + TTL - 1, CREATED).is_err());
        assert_eq!(fixture.balance(), Quantity::from(25_u64));
        assert_eq!(fixture.host.wsv.state_overlay, terminal);
        assert!(fixture.host.drain_contract_events().is_empty());
    }
}

#[test]
fn exact_mint_source_missing_header_and_failed_mint_leave_no_state_or_emission() {
    let mut fixture = Fixture::new();
    assert!(matches!(
        fixture.create(CREATED).unwrap_err().as_unmetered(),
        VMError::PermissionDenied
    ));
    assert!(fixture.host.wsv.state_overlay.is_empty());
    assert!(fixture.host.drain_contract_events().is_empty());
    fixture.host.set_execution_header_time_ms(CREATED);
    fixture.create(CREATED).unwrap();
    fixture.assert_event("MintRequestCreated", 0);
    let pending = fixture.host.wsv.state_overlay.clone();
    fixture.host.wsv.revoke_permission(
        &fixture.mint.subject_id(),
        &PermissionToken::MintAsset(fixture.asset.clone()),
    );
    assert!(fixture.finalize(CREATED + 1, CREATED).is_err());
    assert_eq!(fixture.balance(), Quantity::zero());
    assert_eq!(fixture.host.wsv.state_overlay, pending);
    assert!(fixture.host.drain_contract_events().is_empty());
}
