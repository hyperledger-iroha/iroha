//! Paid deployment and signed binary calls to the governed paired AXT host.

use std::{cell::Cell, num::NonZeroU32};

use super::*;
use integration_tests::manifest::ManifestEncodingBudget;
use iroha::client::{AccountTransactionDraft, FeeQuoteRequest};
use iroha_data_model::{
    isi::smart_contract_code::{
        CommitContractDeployment, RegisterSmartContractBytes, RegisterSmartContractCode,
    },
    nexus::{AxtAnchoredSpendPairV1, AxtAnchoredSpendV1},
    smart_contract::{ContractAddress, ContractAlias, ContractArtifactId},
    transaction::{
        Executable,
        executable::{ContractArgumentRecord, ContractInvocation},
    },
};
use iroha_executor_data_model::permission::smart_contract::CanUseContractPermission;
use ivm_abi::{
    codec::encode_canonical_norito,
    entrypoint::{
        EntrypointArgumentRecordV1, EntrypointValueAtomV1, entrypoint_argument_schema_hash_v1,
    },
    pointer_abi::{PointerType, encode_tlv},
};
use kotodama_lang::compiler::{Compiler, CompilerOptions};

pub(super) struct Deployment {
    address: ContractAddress,
    program: ivm::PreparedContract,
    call_nonce: Cell<u32>,
}

impl Deployment {
    pub(super) fn install(network: &Network, owner: &KeyPair) -> Result<Self> {
        let encoding = ManifestEncodingBudget::new()?;
        let descriptor = ivm_abi::axt::AxtDescriptor {
            dsids: vec![home()],
            touches: Vec::new(),
        };
        let source = format!(
            r#"seiyaku Redeem {{
                permission redeem_spend;
                kotoage fn redeem(bytes raw) authorize(redeem_spend) {{
                    let descriptor = AxtDescriptor::parse("0x{}");
                    axt::begin(descriptor: descriptor);
                    axt::stage_anchored_pair(pair: raw);
                    axt::commit();
                }}
            }}"#,
            hex::encode(encode_canonical_norito(&descriptor)?)
        );
        let profile = ivm::IvmProfileId::C10_AXT_PAIR;
        let code = Compiler::new_with_options(CompilerOptions {
            host_policy: profile.policy(),
            ..Default::default()
        })
        .compile_source(&source)
        .map_err(|error| eyre!("compile paired AXT contract: {error}"))?;
        let program = ivm::prepare_contract_for_profile(code.into(), profile)?;
        let artifact_id = ContractArtifactId::new(home(), program.code_hash());
        let mut manifest = program.manifest().clone();
        manifest.code_hash = Some(artifact_id.code_hash);
        ensure!(manifest.abi_hash == Some(Hash::prehashed(profile.abi_hash())));
        let upload = RegisterSmartContractBytes {
            artifact_id,
            code: program.artifact().to_vec(),
        };
        let register = RegisterSmartContractCode {
            artifact_id,
            manifest: manifest.try_signed(encoding.context(), encoding.max_frame_bytes(), owner)?,
        };
        let account = AccountId::new(owner.public_key().clone());
        let client = network.validators()[0].client_for(&account, owner.private_key().clone());
        let address = ContractAddress::derive(&network.network_id(), &account, 0, home())?;
        let deploy = CommitContractDeployment {
            expected_deploy_nonce: 0,
            contract_address: address.clone(),
            code_hash: artifact_id.code_hash,
            contract_alias: ContractAlias::from_components("redeem", Some("fees"), LABEL)?,
            lease_expiry_ms: None,
            expected_previous_contract_address: None,
        };
        let grant = Grant::account_permission(
            CanUseContractPermission {
                contract: address.clone(),
                permission: "redeem_spend".parse()?,
            },
            account,
        );
        for (step, instructions) in [
            (
                "register",
                vec![InstructionBox::from(upload), register.into()],
            ),
            ("deploy", vec![deploy.into()]),
            ("grant", vec![grant.into()]),
        ] {
            let hash = client
                .submit_all(instructions, fee())
                .wrap_err_with(|| format!("paired AXT contract {step}"))?;
            applied_on_every_validator(network, hash)?;
        }
        Ok(Self {
            address,
            program,
            call_nonce: Cell::new(0),
        })
    }

    pub(super) fn code_hash(&self) -> Hash {
        self.program.code_hash()
    }

    pub(super) fn abi_hash(&self) -> [u8; 32] {
        self.program.profile_id().abi_hash()
    }

    pub(super) fn sign(
        &self,
        network: &Network,
        owner: &KeyPair,
        spends: &[AxtAnchoredSpendV1],
    ) -> Result<SignedTransaction> {
        let pair = AxtAnchoredSpendPairV1::from_spends(spends.try_into()?)?;
        let schema = self
            .program
            .entrypoint_descriptor("redeem")
            .and_then(|entry| entry.argument_schema.as_ref())
            .ok_or_else(|| eyre!("missing redeem argument schema"))?;
        let atoms = vec![EntrypointValueAtomV1::Pointer(encode_tlv(
            PointerType::Blob,
            &encode_canonical_norito(&pair)?,
        )?)];
        ensure!(schema.validate_atoms(&atoms));
        let record = EntrypointArgumentRecordV1 {
            schema_hash: entrypoint_argument_schema_hash_v1(&encode_canonical_norito(schema)?),
            atoms,
        };
        let arguments = ContractArgumentRecord::try_new(encode_canonical_norito(&record)?)?;
        let argument_bytes = arguments.as_bytes().len();
        let invocation = ContractInvocation {
            contract_address: self.address.clone(),
            expected_code_hash: self.code_hash(),
            entrypoint: "redeem".to_owned(),
            arguments: Some(arguments),
        };
        let authority = AccountId::new(owner.public_key().clone());
        let client = network.validators()[0].client_for(&authority, owner.private_key().clone());
        let account = client.account_client();
        let mut payload = account.prepare_transaction(AccountTransactionDraft::new(
            Executable::ContractCall(invocation),
            FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(4_000_000)),
            Default::default(),
        ))?;
        // A fresh outer signature ensures a replay reaches spend authorization
        // even when the exact same pair is submitted after a restart.
        let nonce = self
            .call_nonce
            .get()
            .checked_add(1)
            .and_then(NonZeroU32::new)
            .ok_or_else(|| eyre!("paired AXT transaction nonce exhausted"))?;
        self.call_nonce.set(nonce.get());
        payload.nonce = Some(nonce);
        let quote = client
            .quote_fees(FeeQuoteRequest::AccountSignature { payload: &payload })
            .wrap_err("quote paired AXT transaction")?;
        ensure!(
            payload
                .fee_payment
                .has_same_payer_and_gas_bound(&quote.intent)
        );
        payload.fee_payment = quote.intent;
        let signed = account.sign_transaction(payload)?;
        let wire_bytes = signed.encode_wire_v1()?.len();
        ensure!(wire_bytes <= 1 << 20, "signed pair uses {wire_bytes} bytes");
        eprintln!("paired AXT transaction {nonce} arguments={argument_bytes} wire={wire_bytes}");
        Ok(signed)
    }
}
