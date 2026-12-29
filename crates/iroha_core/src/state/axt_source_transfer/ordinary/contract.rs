//! Signed, paid AXT contract deployment and redemption on a certified child root.

use crate::{
    manifest_signing_test_support::ManifestSigningFixture,
    state::{StateReadOnly, WorldReadOnly},
    sumeragi::test_chain::CertifiedTestChain,
};
use iroha_crypto::{Hash, KeyPair};
use iroha_data_model::{
    ValidationFail,
    account::AuthorityWitness,
    executor::fault::IvmFaultKindV1,
    isi::{
        Grant,
        smart_contract_code::{
            CommitContractDeployment, RegisterSmartContractBytes, RegisterSmartContractCode,
        },
    },
    nexus::{AxtAnchoredSpendPairV1, AxtAnchoredSpendV1, AxtSourceTransferReplayKeyV1},
    smart_contract::{ContractAddress, ContractAlias, ContractArtifactId},
    transaction::{
        Executable, FeePaymentIntent, TransactionBuilder,
        error::TransactionRejectionReason,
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
        combined: bool,
    ) -> Self {
        let descriptor = ivm_abi::axt::AxtDescriptor {
            dsids: vec![home],
            touches: Vec::new(),
        };
        // The issuer signs both the deployed code hash and the selected ABI.
        let (host_policy, stage) = if combined {
            (
                ivm::SyscallPolicy::AbiV1AxtPair,
                "axt::stage_anchored_pair(pair: raw);",
            )
        } else {
            (
                ivm::SyscallPolicy::AbiV1,
                "axt::stage_anchored_spend(spend: AxtAnchoredSpendV1::parse(raw));",
            )
        };
        let source = format!(
            r#"seiyaku Redeem {{
                permission redeem_spend;
                kotoage fn redeem(bytes raw) authorize(redeem_spend) {{
                    let descriptor = AxtDescriptor::parse("0x{}");
                    axt::begin(descriptor: descriptor);
                    {stage}
                    axt::commit();
                }}
            }}"#,
            hex::encode(encode_canonical_norito(&descriptor).unwrap())
        );
        let code = kotodama_lang::compiler::Compiler::new_with_options(
            kotodama_lang::compiler::CompilerOptions {
                host_policy,
                ..Default::default()
            },
        )
        .compile_source(&source)
        .unwrap();
        let program = crate::ivm_test_support::prepare_declared(Arc::<[u8]>::from(code)).unwrap();
        assert_eq!(program.syscall_policy(), host_policy);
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
                permission: "redeem_spend".parse().unwrap(),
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

    pub(super) fn abi_hash(&self) -> [u8; 32] {
        self.program.profile_id().abi_hash()
    }

    fn spend_tlv(spend: &AxtAnchoredSpendV1) -> Vec<u8> {
        encode_tlv(
            PointerType::AxtAnchoredSpendV1,
            &encode_canonical_norito(spend).unwrap(),
        )
        .unwrap()
    }

    fn arguments(&self, payload: &[u8]) -> ContractArgumentRecord {
        let schema = self
            .program
            .entrypoint_descriptor("redeem")
            .unwrap()
            .argument_schema
            .as_ref()
            .unwrap();
        // Sign the public binary record directly. Hex JSON doubles proof bytes
        // and has its own independent document ceiling.
        let atoms = vec![EntrypointValueAtomV1::Pointer(
            encode_tlv(PointerType::Blob, payload).unwrap(),
        )];
        assert!(schema.validate_atoms(&atoms));
        let record = EntrypointArgumentRecordV1 {
            schema_hash: entrypoint_argument_schema_hash_v1(
                &encode_canonical_norito(schema).unwrap(),
            ),
            atoms,
        };
        let encoded = encode_canonical_norito(&record).unwrap();
        ContractArgumentRecord::try_new(encoded).expect("full signed spend fits the argument limit")
    }

    pub(super) fn reject_malformed_inputs(
        &self,
        chain: &mut CertifiedTestChain,
        owner: &KeyPair,
        spend: &AxtAnchoredSpendV1,
    ) {
        // Re-sign each outer Blob so only the nested TLV is malformed.
        // In particular, a valid nested hash cannot authorize trailing bytes.
        let valid = Self::spend_tlv(spend);
        let mut wrong_type = valid.clone();
        wrong_type[..2].copy_from_slice(&(PointerType::Blob as u16).to_be_bytes());
        let mut wrong_version = valid.clone();
        wrong_version[2] ^= 1;
        let mut wrong_hash = valid.clone();
        *wrong_hash.last_mut().unwrap() ^= 1;
        let mut oversized = valid.clone();
        oversized[3..7].copy_from_slice(&u32::MAX.to_be_bytes());
        let mut trailing = valid;
        trailing.push(0);
        use IvmFaultKindV1::{AssertionFailed, NoritoInvalid};
        for (malformed, expected) in [
            (vec![0; 7], AssertionFailed),
            (wrong_type, AssertionFailed),
            (wrong_version, NoritoInvalid),
            (wrong_hash, NoritoInvalid),
            (oversized, AssertionFailed),
            (trailing, AssertionFailed),
        ] {
            let error = self
                .submit_record(chain, owner, self.arguments(&malformed))
                .unwrap_err();
            assert!(
                matches!(error, ValidationFail::IvmFault(ref fault) if fault.kind == expected),
                "{error:?}"
            );
            check_journals(chain, std::slice::from_ref(spend), false);
        }
    }

    pub(super) fn reject_noncanonical_pair(
        &self,
        chain: &mut CertifiedTestChain,
        owner: &KeyPair,
        spends: &[AxtAnchoredSpendV1],
    ) {
        let pair = AxtAnchoredSpendPairV1::from_spends(spends.try_into().unwrap()).unwrap();
        let mut trailing = encode_canonical_norito(&pair).unwrap();
        trailing.push(0);
        let error = self
            .submit_record(chain, owner, self.arguments(&trailing))
            .unwrap_err();
        assert!(
            matches!(error, ValidationFail::IvmFault(ref fault) if fault.kind == IvmFaultKindV1::NoritoInvalid),
            "{error:?}"
        );
        check_journals(chain, spends, false);
    }

    pub(super) fn submit(
        &self,
        chain: &mut CertifiedTestChain,
        owner: &KeyPair,
        spends: &[AxtAnchoredSpendV1],
    ) -> Result<(), ValidationFail> {
        let arguments = match self.program.syscall_policy() {
            ivm::SyscallPolicy::AbiV1AxtPair => {
                let pair = AxtAnchoredSpendPairV1::from_spends(spends.try_into().unwrap()).unwrap();
                let arguments = self.arguments(&encode_canonical_norito(&pair).unwrap());
                // The two original complete TLVs alone exceed the public record cap.
                let separate = spends
                    .iter()
                    .map(|spend| Self::spend_tlv(spend).len())
                    .sum::<usize>();
                assert!(separate > iroha_data_model::transaction::executable::MAX_CONTRACT_ARGUMENT_RECORD_BYTES);
                arguments
            }
            ivm::SyscallPolicy::AbiV1 => {
                assert_eq!(spends.len(), 1);
                self.arguments(&Self::spend_tlv(&spends[0]))
            }
            other => panic!("unexpected host policy {other:?}"),
        };
        self.submit_record(chain, owner, arguments)?;
        let tip = chain.committed(chain.height());
        let envelopes = tip.block().axt_envelopes().unwrap();
        assert_eq!(envelopes[0].spends, spends);
        Ok(())
    }

    fn submit_record(
        &self,
        chain: &mut CertifiedTestChain,
        owner: &KeyPair,
        arguments: ContractArgumentRecord,
    ) -> Result<(), ValidationFail> {
        let at = chain.committed(chain.height()).block_time_ms() + 1;
        let mut builder = TransactionBuilder::new(
            chain.network_id(),
            chain.genesis_account().clone(),
            FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(4_000_000)),
        );
        builder.set_creation_time(Duration::from_millis(at));
        let builder = builder.with_executable(Executable::ContractCall(ContractInvocation {
            contract_address: self.address.clone(),
            expected_code_hash: self.code_hash(),
            entrypoint: "redeem".to_owned(),
            arguments: Some(arguments),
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
        if self.program.syscall_policy() == ivm::SyscallPolicy::AbiV1AxtPair {
            let bytes = signed.encode_wire_v1().unwrap().len();
            assert!(bytes <= 1024 * 1024, "signed pair uses {bytes} bytes");
        }
        let result = chain.commit(vec![signed]);
        let tip = chain.committed(chain.height());
        let block = tip.block();
        let (_, output) = block.network_execution_output_at(0).unwrap();
        let outcome = output.result().as_ref();
        assert_eq!(result, [outcome.is_ok()]);
        let envelopes = block.axt_envelopes().unwrap_or_default();
        assert_eq!(envelopes.len(), usize::from(outcome.is_ok()));
        if let Err(rejection) = outcome {
            let Some(TransactionRejectionReason::Validation(reason)) = rejection.baseline() else {
                panic!("expected a validation failure, got {rejection:?}");
            };
            return Err(reason.clone());
        }
        Ok(())
    }
}

pub(super) fn check_journals(
    chain: &CertifiedTestChain,
    spends: &[AxtAnchoredSpendV1],
    used: bool,
) {
    let world = chain.state().world_view();
    let dsid = spends[0].draft.intent.asset_dsid;
    let count = if used { spends.len() } else { 0 };
    assert_eq!(
        world.axt_handle_counters().get(&dsid).unwrap().next(),
        u64::try_from(count).unwrap() + 1
    );
    assert_eq!(world.axt_spend_nonce_ledger().len(), count);
    assert_eq!(world.axt_source_transfer_replay_ledger().len(), count);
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
