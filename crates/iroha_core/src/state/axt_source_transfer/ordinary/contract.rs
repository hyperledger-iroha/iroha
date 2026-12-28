//! Signed, paid AXT contract deployment and redemption on a certified child root.

use crate::{
    manifest_signing_test_support::ManifestSigningFixture,
    state::{StateReadOnly, WorldReadOnly},
    sumeragi::test_chain::CertifiedTestChain,
};
use iroha_crypto::{Hash, KeyPair};
use iroha_data_model::{
    account::AuthorityWitness,
    isi::{
        Grant,
        smart_contract_code::{
            CommitContractDeployment, RegisterSmartContractBytes, RegisterSmartContractCode,
        },
    },
    nexus::{AxtAnchoredSpendV1, AxtSourceTransferReplayKeyV1},
    smart_contract::{ContractAddress, ContractAlias, ContractArtifactId},
    transaction::{
        Executable, FeePaymentIntent, TransactionBuilder,
        executable::{ContractArgumentRecord, ContractInvocation},
    },
};
use iroha_executor_data_model::permission::smart_contract::CanUseContractPermission;
use iroha_model_base::topology::DataSpaceId;
use ivm_abi::{
    codec::encode_canonical_norito,
    entrypoint::{
        EntrypointArgumentRecordV1, EntrypointValueAtomV1, entrypoint_argument_schema_hash_v1,
    },
    pointer_abi::{PointerType, encode_tlv},
};
use mv::storage::StorageReadOnly;
use std::{num::NonZeroU64, sync::Arc, time::Duration};

pub(super) struct Deployment {
    address: ContractAddress,
    program: ivm::PreparedContract,
}

impl Deployment {
    pub(super) fn install(
        chain: &mut CertifiedTestChain,
        owner: &KeyPair,
        home: DataSpaceId,
        alias: &str,
    ) -> Self {
        let descriptor = ivm_abi::axt::AxtDescriptor {
            dsids: vec![home],
            touches: Vec::new(),
        };
        // The issuer signs the deployed code hash. Both spends must therefore
        // arrive at invocation time. Pass the common proof only once to stay
        // inside the public argument record limit and reassemble both exact TLVs.
        let source = format!(
            r#"seiyaku Redeem {{
                permission redeem_pair;
                kotoage fn redeem(bytes head_a, bytes tail_a, bytes head_b, bytes tail_b, bytes proof) authorize(redeem_pair) {{
                    let descriptor = AxtDescriptor::parse("0x{}");
                    axt::begin(descriptor: descriptor);
                    let first = bytes::concat(bytes::concat(head_a, proof), tail_a);
                    let second = bytes::concat(bytes::concat(head_b, proof), tail_b);
                    axt::stage_anchored_spend(spend: AxtAnchoredSpendV1::parse(first));
                    axt::stage_anchored_spend(spend: AxtAnchoredSpendV1::parse(second));
                    axt::commit();
                }}
            }}"#,
            hex::encode(encode_canonical_norito(&descriptor).unwrap())
        );
        let code = kotodama_lang::compiler::Compiler::new()
            .compile_source(&source)
            .unwrap();
        let program = crate::ivm_test_support::prepare_declared(Arc::<[u8]>::from(code)).unwrap();
        let key = ContractArtifactId::new(home, program.code_hash());
        let signing = ManifestSigningFixture::new();
        let mut manifest = program.manifest().clone();
        manifest.code_hash = Some(key.code_hash);
        let manifest = manifest
            .try_signed(signing.context(), signing.max_frame_bytes(), owner)
            .unwrap();
        let account = chain.genesis_account().clone();
        let address = ContractAddress::derive(&chain.network_id(), &account, 0, home).unwrap();
        let upload = RegisterSmartContractBytes {
            artifact_id: key,
            code: program.artifact().to_vec(),
        };
        let register = RegisterSmartContractCode {
            artifact_id: key,
            manifest,
        };
        let deploy = CommitContractDeployment {
            expected_deploy_nonce: 0,
            contract_address: address.clone(),
            code_hash: key.code_hash,
            contract_alias: ContractAlias::from_components("redeem", Some("wonderland"), alias)
                .unwrap(),
            lease_expiry_ms: None,
            expected_previous_contract_address: None,
        };
        let grant = Grant::account_permission(
            CanUseContractPermission {
                contract: address.clone(),
                permission: "redeem_pair".parse().unwrap(),
            },
            account,
        );
        for instructions in [
            vec![upload.into(), register.into()],
            vec![deploy.into()],
            vec![grant.into()],
        ] {
            let at = chain.committed(chain.height()).block_time_ms() + 1;
            let signed = chain.sign(owner, instructions, at);
            let result = chain.commit(vec![signed]);
            let tip = chain.committed(chain.height());
            let (_, output) = tip.block().network_execution_output_at(0).unwrap();
            assert_eq!(result, [true], "{:?}", output.result());
        }
        Self { address, program }
    }

    pub(super) fn code_hash(&self) -> Hash {
        self.program.code_hash()
    }

    fn arguments(&self, spends: &[AxtAnchoredSpendV1]) -> ContractArgumentRecord {
        assert_eq!(spends.len(), 2);
        let proof = spends[0].draft.proof.as_ref().unwrap().payload.as_slice();
        assert_eq!(
            spends[1].draft.proof.as_ref().unwrap().payload.as_slice(),
            proof
        );
        let bytes = |data: &[u8]| {
            EntrypointValueAtomV1::Pointer(encode_tlv(PointerType::Blob, data).unwrap())
        };
        let split = |spend: &AxtAnchoredSpendV1| {
            let tlv = encode_tlv(
                PointerType::AxtAnchoredSpendV1,
                &encode_canonical_norito(spend).unwrap(),
            )
            .unwrap();
            let start = tlv
                .windows(proof.len())
                .position(|window| window == proof)
                .unwrap();
            (bytes(&tlv[..start]), bytes(&tlv[start + proof.len()..]))
        };
        let (head_a, tail_a) = split(&spends[0]);
        let (head_b, tail_b) = split(&spends[1]);
        let schema = self
            .program
            .entrypoint_descriptor("redeem")
            .unwrap()
            .argument_schema
            .as_ref()
            .unwrap();
        // Sign the public binary record directly. Hex JSON doubles proof bytes
        // and has its own independent document ceiling.
        let atoms = vec![head_a, tail_a, head_b, tail_b, bytes(proof)];
        assert!(schema.validate_atoms(&atoms));
        let record = EntrypointArgumentRecordV1 {
            schema_hash: entrypoint_argument_schema_hash_v1(
                &encode_canonical_norito(schema).unwrap(),
            ),
            atoms,
        };
        let encoded = encode_canonical_norito(&record).unwrap();
        ContractArgumentRecord::try_new(encoded)
            .unwrap_or_else(|e| panic!("AXT arguments with {} proof bytes: {e:?}", proof.len()))
    }

    pub(super) fn submit(
        &self,
        chain: &mut CertifiedTestChain,
        owner: &KeyPair,
        spends: &[AxtAnchoredSpendV1],
        accept: bool,
    ) {
        let at = chain.committed(chain.height()).block_time_ms() + 1;
        let mut builder = TransactionBuilder::new(
            chain.network_id(),
            chain.genesis_account().clone(),
            FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(100_000_000)),
        );
        builder.set_creation_time(Duration::from_millis(at));
        let builder = builder.with_executable(Executable::ContractCall(ContractInvocation {
            contract_address: self.address.clone(),
            expected_code_hash: self.code_hash(),
            entrypoint: "redeem".to_owned(),
            arguments: Some(self.arguments(spends)),
        }));
        let view = chain.state().view();
        let draft = builder.clone().sign(owner.private_key());
        let quote = crate::executor::quote_nexus_fee_admission_draft(
            view.world(),
            view.nexus(),
            view.pipeline(),
            &view.zk().gas,
            draft.payload(),
            &AuthorityWitness::try_from_key(owner.public_key()).unwrap(),
            at,
            crate::smartcontracts::isi::sccp::hold::committed_time_ms(&view).unwrap(),
            chain.height() + 1,
            Some(self.address.dataspace_id().unwrap()),
        )
        .unwrap();
        drop(view);
        let signed = builder
            .with_fee_payment_intent(quote.recommended_intent)
            .sign(owner.private_key());
        let result = chain.commit(vec![signed]);
        let tip = chain.committed(chain.height());
        let block = tip.block();
        let (_, output) = block.network_execution_output_at(0).unwrap();
        assert_eq!(result, [accept], "{:?}", output.result().as_ref().err());
        let envelopes = block.axt_envelopes().unwrap_or_default();
        assert_eq!(envelopes.len(), usize::from(accept));
        if accept {
            assert_eq!(envelopes[0].spends, spends);
        }
    }
}

pub(super) fn check_journals(
    chain: &CertifiedTestChain,
    spends: &[AxtAnchoredSpendV1],
    used: bool,
) {
    let world = chain.state().world_view();
    let dsid = spends[0].draft.intent.asset_dsid;
    assert_eq!(
        world.axt_handle_counters().get(&dsid).unwrap().next(),
        if used { 3 } else { 1 }
    );
    assert_eq!(
        world.axt_spend_nonce_ledger().len(),
        if used { 2 } else { 0 }
    );
    assert_eq!(
        world.axt_source_transfer_replay_ledger().len(),
        if used { 2 } else { 0 }
    );
    if used {
        for spend in spends {
            let nonce = spend.replay_key_v1();
            let key = AxtSourceTransferReplayKeyV1::from_spend_v1(spend).unwrap();
            assert!(world.axt_spend_nonce_ledger().get(&nonce).is_some());
            assert_eq!(
                world
                    .axt_source_transfer_replay_ledger()
                    .get(&key)
                    .unwrap()
                    .issuer_nonce,
                nonce
            );
        }
    }
}
